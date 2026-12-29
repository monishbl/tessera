//! The menu bar's Wi-Fi menu, fed (replaces modules/network/NetworkFeed.qml):
//! while the menu is open, what only the shell knows reaches the network
//! surface as `{"to":"network","wifi":…,"speed":…,"anchorX":…}` (Host::tell),
//! and what the surface asks (`shell::ask("network", [what, …])`) is done
//! here: the speed test, the switch, rescanning, joining, forgetting, Settings.
//!
//! The Wi-Fi networks come from `nmcli` (Quickshell's Networking API is
//! NetworkManager's too): listed while the menu is open, every 4 s (not while
//! the pointer is over the menu or a password is being typed: `hold`), and
//! at once on opening or Rescan. The switch and adapter are core's
//! services::status::Wifi. Joining with a password goes through WifiJoin's
//! script (the password stays off command lines); connecting a known network
//! is `nmcli dev wifi connect`.
//!
//! "Open" is the shell's state (`open` == "wifiMenu", set by the host's
//! Panels); `anchorX` is its state too (Panels.anchorX).

use super::common::*;
use super::speed_test::{format, format_ms, format_bytes, verdict};
use serde_json::{json, Value};
use std::any::Any;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Mutex;
use std::time::Duration;
use tessera_core::host::{Host, Service};
use tessera_core::services::status::Wifi;

const NAME: &str = "NetworkFeed";

/// One row of `nmcli -t -f IN-USE,SSID,SIGNAL,SECURITY dev wifi list`
#[derive(Clone, Debug, PartialEq)]
pub struct Ap {
    pub name: String,
    /// 0..1
    pub signal: f64,
    pub connected: bool,
    pub open: bool,
    pub enterprise: bool,
    /// WEP (its keys are 5, 10, 13 or 26 characters, not WPA's 8 to 63)
    pub wep: bool,
}

/// One `nmcli -t` line's fields: split on ':' that aren't escaped, and every
/// `\x` read as x (nmcli writes ':' as `\:` and '\' as `\\`)
pub fn nm_fields(line: &str) -> Vec<String> {
    let mut out = vec![String::new()];
    let mut it = line.chars();
    while let Some(c) = it.next() {
        match c {
            '\\' => {
                if let Some(n) = it.next() {
                    out.last_mut().unwrap().push(n);
                }
            }
            ':' => out.push(String::new()),
            c => out.last_mut().unwrap().push(c),
        }
    }
    out
}

pub fn parse_list(text: &str) -> Vec<Ap> {
    let mut out: Vec<Ap> = vec![];
    for l in text.lines() {
        let f = nm_fields(l);
        if f.len() < 4 || f[1].is_empty() {
            continue;
        }
        let sec = f[3..].join(":");
        let ap = Ap {
            name: f[1].clone(),
            signal: f[2].parse::<f64>().unwrap_or(0.0) / 100.0,
            connected: f[0] == "*",
            // (OWE: Enhanced Open, encrypted without a password; every open
            // 6 GHz network is one, and it asked for a password; 29 Dec)
            open: sec.trim() == "--" || sec.split_whitespace().all(|w| w == "OWE" || w == "OWE-TM"),
            enterprise: sec.contains("802.1X") || sec.contains("EAP"),
            wep: sec.contains("WEP"),
        };
        // (one row per network: its strongest access point; the connected one wins)
        match out.iter_mut().find(|a| a.name == ap.name) {
            Some(a) => {
                // (its strength the strongest access point's, as Quickshell's
                // network: the connected one may be a weaker one of the same name)
                let best = a.signal.max(ap.signal);
                if ap.connected || (!a.connected && ap.signal > a.signal) {
                    let c = a.connected || ap.connected;
                    *a = Ap { connected: c, ..ap };
                }
                a.signal = best;
            }
            None => out.push(ap),
        }
    }
    out
}

/// What nmcli said, or None when it didn't answer in time (or couldn't
/// start): nothing learnt, not "no networks"
fn answered(r: Option<(i32, String)>) -> Option<String> {
    r.filter(|(code, _)| *code != -1).map(|x| x.1)
}

/// The saved Wi-Fi profiles, (UUID, profile name) (`nmcli -t -f UUID,TYPE,NAME connection show`)
pub fn parse_known(text: &str) -> Vec<(String, String)> {
    text.lines().filter_map(|l| {
        let f = nm_fields(l);
        (f.len() >= 3 && f[1] == "802-11-wireless").then(|| (f[0].clone(), f[2..].join(":")))
    }).collect()
}

/// `nmcli -g connection.uuid,802-11-wireless.ssid connection show uuid …`:
/// each profile's UUID on a line, its network's name on the next
pub fn parse_ssids(text: &str, uuids: &[String]) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    let mut it = text.lines();
    while let Some(l) = it.next() {
        if uuids.iter().any(|u| u == l) {
            if let Some(s) = it.next().filter(|s| !s.is_empty()) {
                out.insert(l.to_string(), s.to_string());
            }
        }
    }
    out
}

/// The saved networks' names (blocking: on a thread), by SSID and not by the
/// profile's name (24 Dec: a saved network whose profile is called otherwise
/// asked for its password again). Asked only for profiles not asked yet or
/// renamed: `kept` has UUID -> (profile name, SSID)
fn known_ssids(profiles: &[(String, String)]) -> BTreeSet<String> {
    static KEPT: Mutex<BTreeMap<String, (String, String)>> = Mutex::new(BTreeMap::new());
    let mut kept = KEPT.lock().unwrap_or_else(|e| e.into_inner());
    kept.retain(|u, v| profiles.iter().any(|(pu, pn)| *pu == *u && *pn == v.0));
    let new: Vec<String> = profiles.iter().filter(|(u, _)| !kept.contains_key(u)).map(|(u, _)| u.clone()).collect();
    if !new.is_empty() {
        let mut cmd = vec!["nmcli", "-e", "no", "-g", "connection.uuid,802-11-wireless.ssid", "connection", "show"];
        for u in &new {
            cmd.extend(["uuid", u.as_str()]);
        }
        let said = crate::util::capture(&cmd, Duration::from_secs(8)).map(|x| x.1).unwrap_or_default();
        let found = parse_ssids(&said, &new);
        for (u, n) in profiles {
            if let Some(s) = found.get(u) {
                kept.insert(u.clone(), (n.clone(), s.clone()));
            }
        }
    }
    // (one not answered for: its profile's name, as before)
    let names: BTreeSet<String> = profiles.iter().map(|(u, n)| kept.get(u).map_or_else(|| n.clone(), |v| v.1.clone())).collect();
    names
}

/// The active Wi-Fi connections' UUIDs (`nmcli -t -f UUID,TYPE connection show --active`)
pub fn active_wifi(text: &str) -> Vec<String> {
    text.lines().filter_map(|l| l.split_once(':')).filter(|(_, t)| *t == "802-11-wireless").map(|(u, _)| u.to_string()).collect()
}

/// Disconnect from the network named `ssid` (blocking: on a thread): its
/// active connection found by SSID, not by the profile's name. 22 Nov:
/// `connection down id <ssid>` did nothing, unsaid, for a profile named
/// otherwise ("Home 1", an imported one). False if it's still up
fn disconnect(ssid: &str) -> bool {
    let t = Duration::from_secs(8);
    let active = crate::util::capture(&["nmcli", "-t", "-f", "UUID,TYPE", "connection", "show", "--active"], t).map(|x| x.1).unwrap_or_default();
    let mut found = false;
    for uuid in active_wifi(&active) {
        let named = crate::util::capture(&["nmcli", "-g", "802-11-wireless.ssid", "connection", "show", "uuid", &uuid], t).map(|x| x.1).unwrap_or_default();
        if named.trim() == ssid {
            found = true;
            if crate::util::capture(&["nmcli", "connection", "down", "uuid", &uuid], Duration::from_secs(20)).map(|x| x.0) != Some(0) {
                return false;
            }
        }
    }
    // (none found by its SSID: the profile's name, as before)
    found || crate::util::capture(&["nmcli", "connection", "down", "id", ssid], Duration::from_secs(20)).is_some_and(|x| x.0 == 0)
}

/// Connected first, then known, then by signal; at most 30 (sortedNow)
pub fn sorted(aps: &[Ap], known: &BTreeSet<String>) -> Vec<Ap> {
    let mut v = aps.to_vec();
    v.sort_by(|a, b| {
        b.connected.cmp(&a.connected)
            .then(known.contains(&b.name).cmp(&known.contains(&a.name)))
            .then(b.signal.partial_cmp(&a.signal).unwrap_or(std::cmp::Ordering::Equal))
    });
    v.truncate(30);
    v
}

/// The `speed` object of the feed, from SpeedTest's bus state
pub fn build_speed(st: &Value) -> Value {
    let stage = st["stage"].as_str().unwrap_or("idle");
    let has_run = stage != "idle" && stage != "error";
    let last = &st["last"];
    let shown: &Value = if has_run { st } else { last };
    let running = st["running"] == true;
    let f = |v: &Value, k: &str| v[k].as_f64().unwrap_or(-1.0);
    let mut parts = vec![];
    if !shown.is_null() && f(shown, "jitter") >= 0.0 {
        parts.push(format!("Jitter {}", format_ms(f(shown, "jitter"))));
    }
    if !shown.is_null() && (f(shown, "loadedDown") >= 0.0 || f(shown, "loadedUp") >= 0.0) {
        parts.push(format!("Under load {} ↓ {} ↑", format_ms(f(shown, "loadedDown")), format_ms(f(shown, "loadedUp"))));
    }
    let join = |a: &str, b: &str, sep: &str| [a, b].iter().filter(|x| !x.is_empty()).cloned().collect::<Vec<_>>().join(sep);
    let s = |v: &Value| v.as_str().unwrap_or("").to_string();
    let srv = if has_run {
        join(&join(&s(&st["server"]["name"]), &s(&st["server"]["location"]), ", "), &s(&st["client"]["isp"]), " · ")
    } else {
        join(&s(&last["server"]), &s(&last["isp"]), " · ")
    };
    let phase = match stage { "latency" => "Measuring ping…", "download" => "Testing download…", "upload" => "Testing upload…", _ => "" };
    let sub = if running { phase.to_string() } else if stage == "done" { format!("Just now · {} used", format_bytes(f(st, "usedBytes").max(0.0))) } else { String::new() };
    let verdict_s = if has_run { verdict(st) } else { verdict(last) };
    json!({
        "running": running, "stage": stage, "sub": sub,
        "lastAt": if !running && stage != "done" && stage != "error" && !last.is_null() { last["at"].as_f64().unwrap_or(0.0) } else { 0.0 },
        "live": if stage == "latency" { format_ms(f(st, "ping")) } else { format(st["live"].as_f64().unwrap_or(0.0)) },
        "progress": st["progress"].as_f64().unwrap_or(0.0),
        "showStats": !shown.is_null() && stage != "error",
        "stats": [
            {"label": "Download", "icon": "arrow-down", "value": format(f(shown, "download")), "active": stage == "download"},
            {"label": "Upload", "icon": "arrow-up", "value": format(f(shown, "upload")), "active": stage == "upload"},
            {"label": "Ping", "icon": "timer", "value": format_ms(f(shown, "ping")), "active": stage == "latency"},
        ],
        "resp": parts.join(" · "), "verdict": verdict_s, "server": srv,
        "error": if stage == "error" { s(&st["error"]) } else { String::new() },
        "action": if running { "Cancel" } else if stage == "done" || stage == "error" { "Test again" } else { "Test speed" },
    })
}

/// A route out, as the speed test's link reading says (SpeedTest.link: `ip
/// route get`'s device)
fn has_route(link: &Value) -> bool {
    !link["iface"].as_str().unwrap_or("").is_empty()
}

/// No network to speak of (audit #156/#173): NetworkManager isn't running,
/// nothing else is found running the network (Backends' wifiService) and
/// there's no route out. The Wi-Fi menu and Settings then hide the
/// connection's details and the saved speed result (an old test's numbers
/// and provider under "No network service is running")
pub fn offline(backends: &Value, link: &Value) -> bool {
    backends["wifiUnmanaged"] == true && backends["wifiService"] != true && !has_route(link)
}

/// Backends as the Wi-Fi menu and Settings say it: "No network service is
/// running" beside a route out (read by the speed test itself) would be
/// false, so it says the network is managed outside Tessera instead
pub fn shown_backends(backends: &Value, link: &Value) -> Value {
    let mut b = backends.clone();
    if b.is_object() && b["wifiUnmanaged"] == true && b["wifiService"] != true && has_route(link) {
        use tessera_core::services::status::{OUTSIDE_REASON, OUTSIDE_SHORT, OUTSIDE_TITLE};
        b["wifiTitle"] = json!(OUTSIDE_TITLE);
        b["wifiReason"] = json!(OUTSIDE_REASON);
        b["wifiShort"] = json!(OUTSIDE_SHORT);
        b["wifiService"] = json!(true);
    }
    b
}

/// The SpeedTest bus state without its saved result while offline: the
/// card says "Test speed", not an old test's numbers
pub fn speed_state(st: &Value, offline: bool) -> Value {
    let mut st = st.clone();
    if offline && st.is_object() {
        st["last"] = Value::Null;
    }
    st
}

/// The Wi-Fi menu's notice when NetworkManager doesn't answer, as WifiList.qml:
/// Backends' title and reason (who manages Wi-Fi instead: iwd, ConnMan…),
/// and its button (start NetworkManager, or open that manager's own app).
/// Before Backends has looked: NetworkManager's own words
pub fn notice(unmanaged: bool, backends: &Value) -> Value {
    if !unmanaged {
        return json!({"title": "", "text": "", "action": "", "busy": false});
    }
    let s = |k: &str| backends[k].as_str().unwrap_or("").to_string();
    let (title, text) = if backends["ready"] == true && !s("wifiTitle").is_empty() {
        (s("wifiTitle"), s("wifiReason"))
    } else {
        ("No network service is running".to_string(), "Tessera's Wi-Fi menus need NetworkManager. Start NetworkManager, or set up another network service.".to_string())
    };
    let action = if backends["canStartNm"] == true {
        "Start NetworkManager".to_string()
    } else if !s("wifiApp").is_empty() {
        format!("Open {}", s("wifiAppName"))
    } else {
        String::new()
    };
    json!({"title": title, "text": text, "action": action, "busy": false})
}

enum M {
    Tick,
    /// the networks around and the saved ones (None: nmcli didn't answer)
    Listed(Option<String>, Option<BTreeSet<String>>),
    Connected(String, bool),
    /// a disconnect ended (the network, whether it went down)
    Down(String, bool),
}

#[derive(Default)]
pub struct NetworkFeed {
    tick: slint::Timer,
    open: bool,
    hovered: bool,
    asking: bool,
    aps: Vec<Ap>,
    known: BTreeSet<String>,
    /// the snapshot the menu shows (refreshed, not live)
    shown: Vec<Ap>,
    failed: String,
    connecting: String,
    listing: bool,
    ticks: u32,
    last_sent: Value,
}

/// What to do with nmcli's last answer about NetworkManager (its age, the answer)
#[derive(Debug, PartialEq)]
pub enum NmAnswer {
    /// fresh: use it
    Kept(bool),
    /// stale: use it, and ask again off the UI thread
    AskAgain(bool),
    /// none yet: ask
    AskNow,
}

pub fn nm_answer(last: Option<(Duration, bool)>) -> NmAnswer {
    match last {
        Some((age, ok)) if age < Duration::from_secs(30) => NmAnswer::Kept(ok),
        Some((_, ok)) => NmAnswer::AskAgain(ok),
        None => NmAnswer::AskNow,
    }
}

impl NetworkFeed {
    /// NetworkManager answers (its run folder, or else nmcli itself: in a
    /// container /run/NetworkManager can be hidden while NetworkManager is
    /// reachable over the system bus, as the QML's Networking sees it).
    /// nmcli's answer is kept 30 s (this is asked on every refresh); once
    /// there is one, asking again runs on a thread and the last answer
    /// stands meanwhile (nmcli on the UI thread hitched the Wi-Fi menu every
    /// 30 s, up to its 2 s timeout)
    fn nm_running() -> bool {
        if !has_tool("nmcli") {
            return false;
        }
        if std::path::Path::new("/run/NetworkManager").exists() {
            return true;
        }
        use std::sync::atomic::{AtomicBool, Ordering};
        static ASKED: Mutex<Option<(std::time::Instant, bool)>> = Mutex::new(None);
        static ASKING: AtomicBool = AtomicBool::new(false);
        fn ask() -> bool {
            crate::util::capture(&["nmcli", "-t", "-f", "RUNNING", "general"], Duration::from_secs(2)).map(|x| x.1.trim() == "running").unwrap_or(false)
        }
        let last = *ASKED.lock().unwrap_or_else(|e| e.into_inner());
        match nm_answer(last.map(|(t, ok)| (t.elapsed(), ok))) {
            NmAnswer::Kept(ok) => ok,
            NmAnswer::AskAgain(ok) => {
                if !ASKING.swap(true, Ordering::SeqCst) {
                    std::thread::spawn(|| {
                        let ok = ask();
                        *ASKED.lock().unwrap_or_else(|e| e.into_inner()) = Some((std::time::Instant::now(), ok));
                        ASKING.store(false, Ordering::SeqCst);
                    });
                }
                ok
            }
            NmAnswer::AskNow => {
                // (the very first time only: nothing to go on yet)
                let ok = ask();
                *ASKED.lock().unwrap_or_else(|e| e.into_inner()) = Some((std::time::Instant::now(), ok));
                ok
            }
        }
    }

    fn list(&mut self, h: &mut Host) {
        // (without NetworkManager: no nmcli every 4 s, only to fail)
        if self.listing || !Self::nm_running() {
            return;
        }
        self.listing = true;
        let send = h.sender(NAME);
        std::thread::spawn(move || {
            let t = Duration::from_secs(8);
            let a = crate::util::capture(&["nmcli", "-t", "-f", "IN-USE,SSID,SIGNAL,SECURITY", "dev", "wifi", "list", "--rescan", "no"], t);
            let k = crate::util::capture(&["nmcli", "-t", "-f", "UUID,TYPE,NAME", "connection", "show"], t);
            send(Box::new(M::Listed(answered(a), answered(k).map(|k| known_ssids(&parse_known(&k))))));
        });
    }

    /// A snapshot, not a live sort (WifiList): taken on opening, on Rescan,
    /// and every few seconds when the pointer isn't over the menu
    fn refresh(&mut self, force: bool) {
        let next = sorted(&self.aps, &self.known);
        if force || next != self.shown {
            self.shown = next;
        }
    }

    /// The list for Settings -> Network (bus "WifiList": the same rows, live,
    /// with this feed's own connect state; DevicesBridge adds WifiJoin's)
    fn publish_list(&self) {
        let nets: Vec<Value> = sorted(&self.aps, &self.known).iter().map(|n| {
            json!({"name": n.name, "signal": n.signal, "connected": n.connected, "known": self.known.contains(&n.name), "open": n.open, "enterprise": n.enterprise})
        }).collect();
        crate::bus::put("WifiList", json!({"networks": nets, "connecting": self.connecting, "failed": self.failed}));
    }

    fn wifi(&self, h: &Host) -> Value {
        let st = h.st.shell.get::<Wifi>().cloned().unwrap_or_default();
        let unmanaged = !Self::nm_running();
        let nets: Vec<Value> = self.shown.iter().map(|n| {
            let joining = super::wifi_join::joining(&n.name);
            let failed = super::wifi_join::failed_for(&n.name);
            let known = self.known.contains(&n.name);
            let connecting = self.connecting == n.name || joining;
            json!({
                "name": n.name, "signal": n.signal, "known": known, "connected": n.connected, "open": n.open, "secured": !n.open, "enterprise": n.enterprise, "wep": n.wep,
                "status": if n.connected { "Connected" } else if connecting { "Connecting…" } else if self.failed == n.name || !failed.is_empty() { "Couldn't connect" } else if known { "Known network" } else { "" },
                "busy": connecting, "failed": failed,
            })
        }).collect();
        json!({
            "adapter": st.present, "enabled": st.enabled, "unmanaged": unmanaged,
            "notice": notice(unmanaged, &shown_backends(&h.state("backends"), &crate::bus::get("SpeedTest")["link"])),
            "networks": nets,
            // (a Wi-Fi sign-in page in the way: the menu's "Sign in to network", CaptivePortal)
            "portal": crate::bus::get("CaptivePortal")["portal"].as_bool().unwrap_or(false),
        })
    }

    fn send(&mut self, h: &mut Host, force: bool) {
        let st = crate::bus::get("SpeedTest");
        let off = offline(&h.state("backends"), &st["link"]);
        let mut v = json!({"wifi": self.wifi(h), "speed": build_speed(&speed_state(&st, off))});
        if let Some(x) = h.state("panels.anchorX").as_f64() {
            v["anchorX"] = json!(x);
        }
        if force || v != self.last_sent {
            self.last_sent = v.clone();
            h.tell("network", v);
        }
    }
}

impl Service for NetworkFeed {
    fn name(&self) -> &'static str {
        NAME
    }
    fn calls(&self) -> &'static [&'static str] {
        &["network"]
    }
    fn start(&mut self, h: &mut Host) {
        h.st.shell.want("status");
        // (the tick runs only while the Wi-Fi menu is open: `settled` sees it
        // open; it woke the shell four times a second for nothing)
    }
    fn settled(&mut self, h: &mut Host) {
        let open = h.state("open") == "wifiMenu";
        if open != self.open {
            self.message(h, Box::new(M::Tick));
        }
    }
    fn call(&mut self, h: &mut Host, call: &str, args: &Value) {
        // `network` [what, …] (the Wi-Fi menu), or `network.<what>` […] (the other crates': the same, without the first word)
        let a = if call == "network" {
            args_list(args)
        } else if let Some(w) = call.strip_prefix("network.") {
            let mut v = vec![json!(w)];
            v.extend(args_list(args));
            v
        } else {
            return;
        };
        // (Settings -> Network's scanner: a fresh list on the bus, the menu untold)
        if str_arg(&a, 0) == "list" {
            self.list(h);
            return;
        }
        let name = str_arg(&a, 1);
        let flag = |i: usize| a.get(i).and_then(Value::as_bool).unwrap_or(false);
        match str_arg(&a, 0).as_str() {
            "hold" => {
                self.hovered = flag(1);
                self.asking = flag(2);
            }
            "speedStart" => h.ask("speedtest.start", Value::Null),
            "speedCancel" => h.ask("speedtest.cancel", Value::Null),
            // a Wi-Fi code read by Live Text (a network to join, {ssid, hidden, security, password})
            "joinWifi" => {
                let w = a.get(1).cloned().unwrap_or(Value::Null);
                if let Some(ssid) = w["ssid"].as_str().filter(|s| !s.is_empty()) {
                    h.ask("wifijoin.join", json!({"ssid": ssid, "hidden": w["hidden"], "security": if w["security"] == "nopass" { "open" } else { "psk" }, "psk": w["password"]}));
                }
            }
            // (the answer read, the state read again: blocked by rfkill, it says why)
            "wifi" | "setWifi" => tessera_core::services::radio::toggle(tessera_core::services::radio::Radio::Wifi, flag(1)),
            "rescan" => {
                crate::util::run_async(&["nmcli", "dev", "wifi", "rescan"]);
                self.refresh(true);
                self.list(h);
            }
            "connect" => {
                if !name.is_empty() {
                    if self.failed == name {
                        self.failed.clear();
                    }
                    self.connecting = name.clone();
                    self.publish_list();
                    let send = h.sender(NAME);
                    let n2 = name.clone();
                    capture_then(vec!["nmcli".into(), "-w".into(), "45".into(), "dev".into(), "wifi".into(), "connect".into(), name], None, move |code, _| send(Box::new(M::Connected(n2, code == 0))));
                }
            }
            "disconnect" => {
                if !name.is_empty() {
                    let send = h.sender(NAME);
                    std::thread::spawn(move || {
                        let ok = disconnect(&name);
                        send(Box::new(M::Down(name, ok)));
                    });
                }
            }
            "join" => {
                // (the password: only here, never logged)
                if let Some(psk) = a.get(2).and_then(Value::as_str) {
                    if !name.is_empty() {
                        self.failed.clear();
                        h.ask("wifijoin.join", json!({"ssid": name, "security": "psk", "psk": psk}));
                    }
                }
            }
            "forget" => {
                if !name.is_empty() {
                    h.ask("wifijoin.forget", json!([name]));
                    h.ask("wifijoin.loadKnown", Value::Null);
                    self.known.remove(&name);
                    self.refresh(true);
                }
            }
            "copy" => {
                if !name.is_empty() {
                    crate::util::run_async(&["wl-copy", "--", &name]);
                }
            }
            "settings" => h.ask("panels.openSettings", json!(["network"])),
            // (the menu's "Sign in to network": the sign-in page, in tessera-web --portal)
            "signIn" => h.ask("portal.open", Value::Null),
            // (the notice's button: start NetworkManager, or open iwd's,
            // ConnMan's… own Wi-Fi app, as WifiList.qml)
            "fix" => {
                if h.state("backends")["canStartNm"] == true {
                    h.ask("backends.fix", json!(["networkmanager"]));
                } else {
                    h.ask("backends.openWifiApp", Value::Null);
                }
            }
            _ => {}
        }
        self.send(h, false);
    }
    fn message(&mut self, h: &mut Host, msg: Box<dyn Any + Send>) {
        let Ok(m) = msg.downcast::<M>() else { return };
        match *m {
            M::Tick => {
                let open = h.state("open") == "wifiMenu";
                if open && !self.open {
                    // Opening: fresh rows and Ookla's tools looked up (as the card does), and said at once
                    self.ticks = 0;
                    self.list(h);
                    // (and a scan, as the QML's Networking starts one when the
                    // menu opens: the cached list can hold only a few networks;
                    // the next look, in a few seconds, has what it found)
                    if Self::nm_running() {
                        crate::util::run_async(&["nmcli", "dev", "wifi", "rescan"]);
                    }
                    self.refresh(true);
                    h.ask("speedtest.probe", Value::Null);
                    self.open = true;
                    if !self.tick.running() {
                        let send = h.sender(NAME);
                        self.tick.start(slint::TimerMode::Repeated, Duration::from_millis(250), move || send(Box::new(M::Tick)));
                    }
                    self.send(h, true);
                    return;
                }
                if !open {
                    self.tick.stop();
                    self.open = false;
                    self.hovered = false;
                    self.asking = false;
                    return;
                }
                self.ticks += 1;
                if self.ticks % 16 == 0 {
                    self.list(h);
                }
                self.send(h, false);
            }
            M::Listed(a, k) => {
                self.listing = false;
                // (no answer, NetworkManager busy: the last one stands; the
                // whole list went and came back 4 s later)
                if let Some(a) = a {
                    self.aps = parse_list(&a);
                }
                if let Some(k) = k {
                    self.known = k;
                }
                // not while the pointer is over the menu or a password is being typed
                if !self.hovered && !self.asking {
                    self.refresh(false);
                }
                if self.shown.is_empty() {
                    self.refresh(true);
                }
                self.publish_list();
                if self.open {
                    self.send(h, false);
                }
            }
            M::Down(name, ok) => {
                if !ok {
                    crate::input::common_island::post(h, json!({"kind": "custom", "key": "network", "icon": "wifi-slash", "title": "Couldn't disconnect", "subtitle": format!("{name} is still connected. Try again, or turn Wi-Fi off.")}), 6000);
                }
                // (the end state read again, not assumed)
                self.list(h);
            }
            M::Connected(name, ok) => {
                if self.connecting == name {
                    self.connecting.clear();
                }
                if !ok {
                    self.failed = name;
                } else if self.failed == name {
                    self.failed.clear();
                }
                self.publish_list();
                self.list(h);
                if self.open {
                    self.send(h, false);
                }
            }
        }
    }
    fn quit(&mut self, _h: &mut Host) {
        self.tick.stop();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_answer_is_not_an_empty_list() {
        assert_eq!(answered(Some((0, String::new()))), Some(String::new()));
        assert_eq!(answered(Some((10, "x".into()))), Some("x".into()));
        assert_eq!(answered(Some((-1, String::new()))), None);
        assert_eq!(answered(None), None);
    }

    #[test]
    fn nmcli_escapes_are_undone_once() {
        assert_eq!(nm_fields(r"*:Cafe\\Bar:80:WPA2"), vec!["*", r"Cafe\Bar", "80", "WPA2"]);
        assert_eq!(nm_fields(r" :a\:b:50:"), vec![" ", "a:b", "50", ""]);
        assert_eq!(parse_list("*:Cafe\\\\Bar:80:WPA2\n")[0].name, r"Cafe\Bar");
        for (sec, open) in [("", true), ("--", true), ("OWE", true), ("OWE-TM", true), ("WPA2", false), ("WPA3", false), ("WPA2 802.1X", false)] {
            assert_eq!(parse_list(&format!(":Cafe:80:{sec}\n"))[0].open, open, "{sec}");
        }
    }

    #[test]
    fn active_wifi_connections() {
        let t = "1111-aaaa:802-11-wireless\n2222-bbbb:802-3-ethernet\n3333-cccc:wireguard\n4444-dddd:802-11-wireless\n";
        assert_eq!(active_wifi(t), vec!["1111-aaaa".to_string(), "4444-dddd".to_string()]);
        assert!(active_wifi("").is_empty());
    }

    #[test]
    fn nmcli_is_asked_on_the_ui_thread_only_the_first_time() {
        assert_eq!(nm_answer(None), NmAnswer::AskNow);
        assert_eq!(nm_answer(Some((Duration::from_secs(5), true))), NmAnswer::Kept(true));
        assert_eq!(nm_answer(Some((Duration::from_secs(31), false))), NmAnswer::AskAgain(false));
    }

    #[test]
    fn the_notice_names_who_manages_wifi() {
        assert_eq!(notice(false, &Value::Null)["title"], "");
        // (Backends not ready yet: NetworkManager's own words, no button)
        assert_eq!(notice(true, &Value::Null)["title"], "No network service is running");
        assert_eq!(notice(true, &Value::Null)["action"], "");
        let iwd = json!({"ready": true, "wifiTitle": "Wi-Fi is managed by iwd", "wifiReason": "Tessera's Wi-Fi menus need NetworkManager. Use iwgtk to choose a network.", "canStartNm": false, "wifiApp": "iwgtk", "wifiAppName": "iwgtk"});
        let n = notice(true, &iwd);
        assert_eq!(n["title"], "Wi-Fi is managed by iwd");
        assert_eq!(n["action"], "Open iwgtk");
        let stopped = json!({"ready": true, "wifiTitle": "No network service is running", "wifiReason": "…installed but not running.", "canStartNm": true, "wifiApp": ""});
        assert_eq!(notice(true, &stopped)["action"], "Start NetworkManager");
        // (systemd-networkd with no Wi-Fi app: no button)
        let b = json!({"ready": true, "wifiTitle": "Wi-Fi is managed by systemd-networkd", "wifiReason": "x", "canStartNm": false, "wifiApp": ""});
        assert_eq!(notice(true, &b)["action"], "");
        // (a non-Latin Wi-Fi name in a list: kept whole)
        let aps = parse_list("*:Кафе 🙂:70:WPA2\n:東京\\:5G:40:\n");
        assert_eq!(aps[0].name, "Кафе 🙂");
        assert_eq!(aps[1].name, "東京:5G");
    }

    #[test]
    fn no_network_hides_the_connection_and_says_who_runs_it() {
        let none = json!({"ready": true, "wifiUnmanaged": true, "wifiService": false, "wifiTitle": "No network service is running", "wifiReason": "x"});
        let no_link = json!({});
        let link = json!({"iface": "wlan0", "kind": "wifi"});
        assert!(offline(&none, &no_link));
        assert!(!offline(&none, &link));
        // NetworkManager running, or iwd: never offline, whatever the link
        assert!(!offline(&json!({"wifiUnmanaged": false}), &no_link));
        assert!(!offline(&json!({"wifiUnmanaged": true, "wifiService": true}), &no_link));
        // (Backends not looked yet: nothing hidden)
        assert!(!offline(&Value::Null, &no_link));
        // a route out beside "no service": managed outside Tessera
        assert_eq!(shown_backends(&none, &no_link)["wifiTitle"], "No network service is running");
        let b = shown_backends(&none, &link);
        assert_eq!(b["wifiTitle"], tessera_core::services::status::OUTSIDE_TITLE);
        assert_eq!(notice(true, &b)["title"], tessera_core::services::status::OUTSIDE_TITLE);
        // offline: the saved result goes, a test still shows
        let st = json!({"stage": "idle", "running": false, "last": {"at": 5.0, "download": 100e6}});
        assert_eq!(build_speed(&speed_state(&st, true))["showStats"], false);
        assert_eq!(build_speed(&speed_state(&st, true))["lastAt"], 0.0);
        assert_eq!(build_speed(&speed_state(&st, false))["showStats"], true);
    }

    #[test]
    fn lists_networks_and_keeps_the_strongest() {
        let t = "*:Home:82:WPA2\n:Home:60:WPA2\n:Cafe\\: 5G:45:\n:Office:70:WPA2 802.1X\n::50:WPA2\n";
        let aps = parse_list(t);
        assert_eq!(aps.len(), 3);
        assert!(aps[0].connected && aps[0].signal == 0.82 && !aps[0].open);
        assert!(aps[1].name == "Cafe: 5G" && aps[1].open);
        assert!(aps[2].enterprise);
        let saved = parse_known("u-1:802-11-wireless:Home\nu-2:vpn:VPN\nu-3:802-11-wireless:Cafe\\: 5G\n");
        assert_eq!(saved, vec![("u-1".to_string(), "Home".to_string()), ("u-3".to_string(), "Cafe: 5G".to_string())]);
        // (the network's name, not the profile's; one that gave none is left out)
        let ids: Vec<String> = saved.iter().map(|x| x.0.clone()).collect();
        let by_id = parse_ssids("u-1\nHome Wi-Fi\n\nu-3\n\n", &ids);
        assert_eq!((by_id.len(), by_id["u-1"].as_str()), (1, "Home Wi-Fi"));
        let known: BTreeSet<String> = saved.into_iter().map(|(_, n)| n).collect();
        let s = sorted(&aps, &known);
        assert_eq!(s[0].name, "Home");
        assert_eq!(s[1].name, "Cafe: 5G"); // known before the stronger unknown
    }

    #[test]
    fn the_speed_object() {
        let idle = json!({"stage": "idle", "running": false, "last": {"at": 5.0, "download": 100e6, "upload": 20e6, "ping": 10.0, "jitter": 2.0, "loadedDown": 30.0, "loadedUp": 40.0, "server": "Cloudflare AMS", "isp": "Fiber"}});
        let s = build_speed(&idle);
        assert_eq!((s["action"].as_str(), s["lastAt"].as_f64(), s["server"].as_str()), (Some("Test speed"), Some(5.0), Some("Cloudflare AMS · Fiber")));
        assert_eq!(s["stats"][0]["value"], "100 Mbps");
        assert_eq!(s["resp"], "Jitter 2.0 ms · Under load 30 ms ↓ 40 ms ↑");
        let run = json!({"stage": "download", "running": true, "live": 42e6, "progress": 0.4, "ping": 12.0, "download": -1.0, "upload": -1.0});
        let r = build_speed(&run);
        assert_eq!((r["sub"].as_str(), r["live"].as_str(), r["action"].as_str()), (Some("Testing download…"), Some("42.0 Mbps"), Some("Cancel")));
        assert_eq!(r["stats"][0]["active"], true);
        let err = build_speed(&json!({"stage": "error", "error": "offline"}));
        assert_eq!((err["showStats"].as_bool(), err["error"].as_str(), err["action"].as_str()), (Some(false), Some("offline"), Some("Test again")));
    }
}
