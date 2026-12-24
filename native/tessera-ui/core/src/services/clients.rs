//! Hyprland's windows (j/clients) and monitors (j/monitors), for the dock
//! and later the switcher and overview: what's open, where, which one is in
//! front, which want attention. Like services::hypr, a thread follows the
//! event socket and sends a fresh `Windows` after each burst of relevant
//! events.

use crate::services::hypr::request;
use crate::Msg;
use serde::Deserialize;
use smithay_client_toolkit::reexports::calloop::channel::Sender;
use std::collections::BTreeSet;
use std::io::{BufRead, BufReader};
use std::os::unix::net::UnixStream;
use std::time::Duration;

#[derive(Deserialize, Default, Clone, Debug, PartialEq)]
pub struct WsRef {
    #[serde(default)]
    pub id: i32,
    #[serde(default)]
    pub name: String,
}

#[derive(Deserialize, Default, Clone, Debug, PartialEq)]
pub struct Client {
    pub address: String,
    #[serde(default)]
    pub class: String,
    #[serde(default)]
    pub title: String,
    /// the class and title it opened with (what a window rule sees)
    #[serde(default, rename = "initialClass")]
    pub initial_class: String,
    #[serde(default, rename = "initialTitle")]
    pub initial_title: String,
    #[serde(default)]
    pub pid: i64,
    #[serde(default)]
    pub workspace: WsRef,
    #[serde(default)]
    pub at: (i32, i32),
    #[serde(default)]
    pub size: (i32, i32),
    #[serde(default)]
    pub hidden: bool,
    #[serde(default)]
    pub mapped: bool,
    #[serde(default)]
    pub fullscreen: i32,
    #[serde(default)]
    pub monitor: i32,
    // (the Overview, Mission Control and the switcher: stacking, recency, tabs)
    #[serde(default)]
    pub floating: bool,
    /// 0: focused last (Hyprland's focusHistoryID; 999 when it doesn't say)
    #[serde(default = "far", rename = "focusHistoryID")]
    pub focus_history_id: i32,
    #[serde(default)]
    pub grouped: Vec<String>,
    /// Kept on all spaces (above the others; the window controls hide under it)
    #[serde(default)]
    pub pinned: bool,
}

fn far() -> i32 {
    999
}

impl Client {
    /// Put out of sight: minimized (the dock's) or stepped aside for Show Desktop
    pub fn aside(&self) -> bool {
        matches!(self.workspace.name.as_str(), "special:minimized" | "special:tessera-desktop")
    }
    /// Waiting in a stage of Stage Manager's that isn't shown
    pub fn parked(&self) -> bool {
        self.workspace.name == "special:stage"
    }
    pub fn minimized(&self) -> bool {
        self.workspace.name == "special:minimized"
    }
}

#[derive(Deserialize, Default, Clone, Debug, PartialEq)]
pub struct Monitor {
    pub id: i32,
    pub name: String,
    /// make, model and serial ("Dell Inc. DELL U2720Q 7ABC…"; automations match it)
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub x: i32,
    #[serde(default)]
    pub y: i32,
    #[serde(default)]
    pub width: i32,
    #[serde(default)]
    pub height: i32,
    #[serde(default = "one")]
    pub scale: f32,
    #[serde(default)]
    pub transform: i32,
    #[serde(default, rename = "activeWorkspace")]
    pub active: WsRef,
    #[serde(default)]
    pub focused: bool,
}

fn one() -> f32 {
    1.0
}

/// A raw `j/monitors` entry's size in layout (logical) pixels: its mode over
/// its scale, turned for a rotated output (the mode is the panel's own way up)
pub fn logical_of(m: &serde_json::Value) -> (f64, f64) {
    let s = m["scale"].as_f64().filter(|s| *s > 0.0).unwrap_or(1.0);
    let (w, h) = (m["width"].as_f64().unwrap_or(0.0) / s, m["height"].as_f64().unwrap_or(0.0) / s);
    if m["transform"].as_i64().unwrap_or(0) % 2 == 1 {
        (h, w)
    } else {
        (w, h)
    }
}

impl Monitor {
    /// Its size in layout (logical) pixels
    pub fn logical(&self) -> (f32, f32) {
        let (w, h) = (self.width as f32 / self.scale.max(0.1), self.height as f32 / self.scale.max(0.1));
        if self.transform % 2 == 1 {
            (h, w)
        } else {
            (w, h)
        }
    }
}

#[derive(Default, Clone, Debug)]
pub struct Windows {
    /// In Hyprland's order (oldest first, as Quickshell's toplevels)
    pub clients: Vec<Client>,
    pub monitors: Vec<Monitor>,
    /// The window in front ("" none)
    pub active: String,
    /// Windows asking for attention (urgent), until they're focused
    pub urgent: BTreeSet<String>,
}

impl Windows {
    pub fn monitor(&self, name: &str) -> Option<&Monitor> {
        self.monitors.iter().find(|m| m.name == name)
    }
    pub fn focused_monitor(&self) -> Option<&Monitor> {
        self.monitors.iter().find(|m| m.focused).or(self.monitors.first())
    }
    pub fn active_client(&self) -> Option<&Client> {
        self.clients.iter().find(|c| c.address == self.active)
    }

    /// Whether any window on this monitor's visible space overlaps a rectangle
    /// (monitor-local logical x, y, w, h): Desktop.qml's covered()
    pub fn covered(&self, monitor: &str, r: (f32, f32, f32, f32)) -> bool {
        let Some(m) = self.monitor(monitor) else { return false };
        self.clients.iter().filter(|c| c.workspace.id == m.active.id && c.mapped && !c.hidden).any(|c| {
            let (x, y) = ((c.at.0 - m.x) as f32, (c.at.1 - m.y) as f32);
            x < r.0 + r.2 && x + c.size.0 as f32 > r.0 && y < r.1 + r.3 && y + c.size.1 as f32 > r.1
        })
    }
}

#[derive(Deserialize, Default)]
struct Active {
    #[serde(default)]
    address: String,
}

fn snapshot(urgent: &BTreeSet<String>) -> Option<Windows> {
    let mut clients: Vec<Client> = serde_json::from_str(&request("j/clients").ok()?).ok()?;
    // (tessera-web --render's, should one ever be mapped: in no list of the shell's)
    clients.retain(|c| !crate::weblink::is_render_class(&c.class));
    let monitors: Vec<Monitor> = serde_json::from_str(&request("j/monitors").ok()?).ok()?;
    let active: Active = serde_json::from_str(&request("j/activewindow").ok()?).unwrap_or_default();
    let urgent = urgent.iter().filter(|a| clients.iter().any(|c| &c.address == *a)).cloned().collect();
    Some(Windows { clients, monitors, active: active.address, urgent })
}

const RELEVANT: &[&str] = &[
    "openwindow>>", "closewindow>>", "movewindow>>", "movewindowv2>>", "activewindowv2>>",
    "changefloatingmode>>", "fullscreen>>", "workspacev2>>", "focusedmonv2>>", "monitoraddedv2>>", "monitorremovedv2>>",
    "urgent>>", "minimized>>", "resizewindow>>", "pin>>",
    // (dynamic spaces close a gap: the windows stay, their space's number changes)
    "changeworkspaceid>>",
];

/// "0x55d1…" from an event's first field (Hyprland gives it without the 0x)
fn address(field: &str) -> String {
    let a = field.split(',').next().unwrap_or("").trim();
    if a.starts_with("0x") { a.to_string() } else { format!("0x{a}") }
}

/// What an event does to the urgent set: urgent>>ADDR adds it, focusing a
/// window (activewindowv2>>ADDR) or closing it (closewindow>>ADDR: Hyprland
/// gives its address to a later window) clears it
pub fn note_urgent(urgent: &mut BTreeSet<String>, line: &str) {
    if let Some(a) = line.strip_prefix("urgent>>") {
        urgent.insert(address(a));
    } else if let Some(a) = line.strip_prefix("activewindowv2>>").or_else(|| line.strip_prefix("closewindow>>")) {
        urgent.remove(&address(a));
    }
}

pub fn spawn(tx: Sender<Msg>) {
    std::thread::spawn(move || {
        let mut urgent = BTreeSet::new();
        loop {
            // (not known yet: look again, as for a failed connect; returning
            // here left the dock and the switcher without windows for good, 24 Dec)
            let Some(path) = crate::services::hypr::dir().map(|d| d.join(".socket2.sock")) else {
                std::thread::sleep(Duration::from_secs(1));
                continue;
            };
            let Ok(stream) = UnixStream::connect(path) else {
                std::thread::sleep(Duration::from_secs(1));
                continue;
            };
            // (once connected: a change in between was missed until the next; 24 Dec)
            if let Some(s) = snapshot(&urgent) {
                if tx.send(Msg::Data(Box::new(s))).is_err() {
                    return;
                }
            }
            let mut r = BufReader::new(stream);
            // (bytes per line, made text lossily: audit #193)
            let mut raw: Vec<u8> = Vec::new();
            let mut burst = crate::services::hypr::Burst::default();
            loop {
                let _ = r.get_ref().set_read_timeout(burst.wait());
                match r.read_until(b'\n', &mut raw) {
                    Ok(0) => break,
                    Ok(_) => {
                        let line = String::from_utf8_lossy(&raw).into_owned();
                        note_urgent(&mut urgent, line.trim_end());
                        burst.feed(&line, RELEVANT);
                        raw.clear();
                    }
                    Err(e) if matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut) => {}
                    Err(_) => break,
                }
                // (title changes at most once a second: hypr::Burst)
                if r.buffer().is_empty() && burst.due() {
                    if let Some(s) = snapshot(&urgent) {
                        if tx.send(Msg::Data(Box::new(s))).is_err() {
                            return;
                        }
                    }
                }
            }
            std::thread::sleep(Duration::from_millis(500));
        }
    });
}

/// "address:0x…" for a dispatch
fn sel(address: &str) -> String {
    format!("address:{}", if address.starts_with("0x") { address.to_string() } else { format!("0x{address}") })
}

fn dispatch(cmds: Vec<String>) {
    // (in order with every other dispatch: hypr::IN_ORDER)
    for c in cmds {
        crate::services::hypr::dispatch(c);
    }
}

/// The one used last of these: Hyprland's focus order (0 is the window in
/// front), not the list's, which is by age (24 Dec: the dock's click brought
/// the newest window, not the last used). Windows it doesn't rank come last.
pub fn latest<'a>(wins: impl IntoIterator<Item = &'a Client>) -> Option<&'a Client> {
    // (min_by_key keeps the first of equals: the newest of the unranked, so from the end)
    let mut v: Vec<&Client> = wins.into_iter().collect();
    v.reverse();
    v.into_iter().min_by_key(|c| if c.focus_history_id < 0 { far() } else { c.focus_history_id })
}

/// Bring a window to the front
pub fn focus(address: &str) {
    dispatch(vec![format!("hl.dsp.focus({{ window = \"{}\" }})", sel(address))]);
}

/// A minimized or set-aside window back onto a space, and in front (Apps.restore)
pub fn restore(address: &str, workspace: i32) {
    let s = sel(address);
    dispatch(vec![
        format!("hl.dsp.window.move({{ workspace = {workspace}, follow = true, window = \"{s}\" }})"),
        format!("hl.dsp.focus({{ window = \"{s}\" }})"),
    ]);
}

pub fn close(address: &str) {
    dispatch(vec![format!("hl.dsp.window.close({{ window = \"{}\" }})", sel(address))]);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_hyprlands_clients() {
        let j = r#"[{"address":"0x5f1","mapped":true,"hidden":false,"at":[100,1000],"size":[800,600],"workspace":{"id":1,"name":"1"},"floating":false,"monitor":0,"class":"foot","title":"~","pid":42,"fullscreen":0},
                    {"address":"0x5f2","mapped":true,"hidden":false,"at":[0,0],"size":[10,10],"workspace":{"id":-99,"name":"special:minimized"},"monitor":0,"class":"firefox","title":"News","pid":43,"fullscreen":0}]"#;
        let c: Vec<Client> = serde_json::from_str(j).unwrap();
        assert_eq!(c[0].class, "foot");
        assert!(!c[0].aside() && c[1].minimized() && c[1].aside());
        let m: Vec<Monitor> = serde_json::from_str(r#"[{"id":0,"name":"DP-1","x":0,"y":0,"width":3840,"height":2160,"scale":2.0,"transform":0,"activeWorkspace":{"id":1,"name":"1"},"focused":true}]"#).unwrap();
        assert_eq!(m[0].logical(), (1920.0, 1080.0));
        let w = Windows { clients: c, monitors: m, ..Default::default() };
        // the dock's resting place at the bottom: foot reaches into it, the minimized one doesn't count
        assert!(w.covered("DP-1", (700.0, 1000.0, 500.0, 80.0)));
        assert!(!w.covered("DP-1", (1000.0, 1000.0, 500.0, 80.0)));
        assert!(!w.covered("HDMI-A-1", (0.0, 0.0, 9999.0, 9999.0)));
    }

    #[test]
    fn the_window_used_last_wins_over_the_newest() {
        let c = |a: &str, recent: i32| Client { address: a.into(), focus_history_id: recent, ..Default::default() };
        // oldest first, as Hyprland lists them; the newest was used longest ago
        let l = [c("a", 3), c("b", 1), c("n", 7)];
        assert_eq!(latest(&l).map(|c| c.address.as_str()), Some("b"));
        // not ranked (-1, or not said): after the ranked ones, the newest of them first
        let l = [c("x", -1), c("r", 40), c("y", 999)];
        assert_eq!(latest(&l).map(|c| c.address.as_str()), Some("r"));
        let l = [c("x", -1), c("y", 999)];
        assert_eq!(latest(&l).map(|c| c.address.as_str()), Some("y"));
        assert!(latest(&[]).is_none());
    }

    #[test]
    fn urgent_until_focused() {
        let mut u = BTreeSet::new();
        note_urgent(&mut u, "urgent>>5f1");
        assert!(u.contains("0x5f1"));
        note_urgent(&mut u, "activewindowv2>>5f2");
        assert!(u.contains("0x5f1"));
        note_urgent(&mut u, "activewindowv2>>5f1");
        assert!(u.is_empty());
        // (closed unfocused: its address is free for the next window)
        note_urgent(&mut u, "urgent>>5f3");
        note_urgent(&mut u, "closewindow>>5f3");
        assert!(u.is_empty());
    }
}
