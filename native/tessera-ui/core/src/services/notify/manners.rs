//! Your say over banners, beyond Focus (24 Dec): apps you turned off
//! (`notifications.off`), what banners stay quiet for (`notifications.quietWhile`:
//! full screen, Game Mode, sharing, recording and mirroring the screen, all
//! off until you say so; each is offered once, on the banner itself), and what
//! a banner says while others can see the screen (`notifications.hideShared`).
//! What must be seen (critical ones, the battery running out) always shows.

use super::model::{Note, CRITICAL};
use crate::services::ai::private;
use crate::services::hypr::Snapshot;
use serde_json::Value;

/// What banners can stay quiet for: (its key in the settings, the offer's
/// question). The first that holds is the one asked about
pub const SITUATIONS: [(&str, &str); 5] = [
    ("sharing", "Hide banners while you share your screen?"),
    ("mirroring", "Hide banners while your screen is mirrored?"),
    ("recording", "Hide banners while you record the screen?"),
    ("game", "Hide banners during Game Mode?"),
    ("fullscreen", "Hide banners while an app is full screen?"),
];

/// What's going on now
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Now {
    pub fullscreen: bool,
    pub game: bool,
    /// a whole display is shared (one shared window doesn't show banners)
    pub sharing: bool,
    pub recording: bool,
    pub mirroring: bool,
}

impl Now {
    pub fn is(&self, kind: &str) -> bool {
        match kind {
            "fullscreen" => self.fullscreen,
            "game" => self.game,
            "sharing" => self.sharing,
            "recording" => self.recording,
            "mirroring" => self.mirroring,
            _ => false,
        }
    }
    /// The shell's part of it (all but full screen), as it sends it
    pub fn from_shell(v: &Value) -> Now {
        let b = |k: &str| v[k].as_bool().unwrap_or(false);
        Now { fullscreen: false, game: b("game"), sharing: b("sharing"), recording: b("recording"), mirroring: b("mirroring") }
    }
}

/// The privacy service's `privacy.screen`: is a whole display shared?
pub fn display_shared(screen: &Value) -> bool {
    match screen["count"].as_i64().unwrap_or(0) {
        ..=0 => false,
        1 => screen["window"] != true,
        _ => true,
    }
}

/// A window in real full screen on what `monitor` shows (maximized isn't:
/// Hyprland's 1)
pub fn fullscreen_on(s: &Snapshot, monitor: &str) -> bool {
    let Some(ws) = s.active.get(monitor) else { return false };
    s.clients.iter().any(|c| c.fullscreen & 2 != 0 && !c.hidden && c.workspace.id == *ws)
}

fn has(cfg: &Value, key: &str, what: &str) -> bool {
    !what.is_empty() && cfg["notifications"][key].as_array().is_some_and(|a| a.iter().filter_map(Value::as_str).any(|x| x.trim().to_lowercase() == what.to_lowercase()))
}

/// Never silenced: critical ones, and the battery running out (the computer's
/// or a headset's, before it's critical too)
pub fn vital(n: &Note) -> bool {
    n.urgency == CRITICAL || vital_battery(n)
}

fn vital_battery(n: &Note) -> bool {
    (n.key == "battery" || n.key.starts_with("bt:")) && ["battery-caution", "battery-low", "battery-empty"].contains(&n.app_icon.as_str())
}

/// The name to turn an app off by (None: it can't be: the shell's own
/// notices, or an app that doesn't say who it is)
pub fn app_name(n: &Note) -> Option<&str> {
    if n.app_name.eq_ignore_ascii_case("tessera") {
        return None;
    }
    [n.app_name.trim(), n.desktop_entry.trim()].into_iter().find(|s| !s.is_empty())
}

/// You turned this app's banners off (by its name or its desktop entry)
pub fn app_off(n: &Note, cfg: &Value) -> bool {
    !vital(n) && app_name(n).is_some() && (has(cfg, "off", n.app_name.trim()) || has(cfg, "off", n.desktop_entry.trim()))
}

/// Something you chose quiet for is going on
pub fn quiet_now(n: &Note, cfg: &Value, now: &Now) -> bool {
    !vital(n) && SITUATIONS.iter().any(|(k, _)| now.is(k) && has(cfg, "quietWhile", k))
}

/// What to offer on this banner: the first thing going on that quiet would
/// have helped with, never offered before
pub fn offer(n: &Note, cfg: &Value, now: &Now) -> Option<&'static str> {
    if vital(n) {
        return None;
    }
    SITUATIONS.iter().map(|(k, _)| *k).find(|k| now.is(k) && !has(cfg, "quietWhile", k) && !has(cfg, "quietOffered", k))
}

pub fn question(kind: &str) -> &'static str {
    SITUATIONS.iter().find(|(k, _)| *k == kind).map_or("", |(_, q)| q)
}

/// Others can see the screen: a banner says only which app it's from
pub fn hide_text(cfg: &Value, now: &Now) -> bool {
    (now.sharing || now.mirroring) && cfg["notifications"]["hideShared"].as_bool().unwrap_or(true)
}

/// This banner's words are hidden: not the shell's own notices, which hold
/// nothing private
pub fn hides(n: &Note, cfg: &Value, now: &Now) -> bool {
    hide_text(cfg, now) && !n.app_name.eq_ignore_ascii_case("tessera") && !vital_battery(n)
}

/// A list in the settings (`notifications.<key>`) with entries added and
/// taken out, any case; written in order with the other settings
pub fn change_list(key: &'static str, add: Vec<String>, gone: Vec<String>) {
    crate::cfgfile::edit_config_later(move |m| {
        let was: Vec<String> = m.get("notifications").and_then(|n| n[key].as_array()).map(|a| a.iter().filter_map(|x| x.as_str().map(String::from)).collect()).unwrap_or_default();
        let next = private::added(&private::removed(&was, &gone), &add);
        next != was && crate::cfgfile::put_path(m, &format!("notifications.{key}"), serde_json::json!(next))
    });
}

/// How an app is written in `notifications.off`: its name and its desktop entry
pub fn off_entries(n: &Note) -> Vec<String> {
    private::entries_for(&n.app_name, &n.desktop_entry)
}

/// What it says instead
pub const HIDDEN: &str = "Hidden while others can see your screen";

/// The note as others may see it: no words, no picture, no buttons of the app's
pub fn hidden(n: &Note) -> Note {
    let mut h = n.clone();
    h.summary = "New notification".into();
    h.body = HIDDEN.into();
    h.image.clear();
    // (some apps send the sender's picture as the icon's file)
    if h.app_icon.contains('/') {
        h.app_icon.clear();
    }
    h.actions.retain(|a| a.id == "default");
    h.has_inline_reply = false;
    h.changes.truncate(0);
    h
}

#[cfg(test)]
mod tests {
    use super::super::model::{route, Action, Route};
    use super::*;
    use crate::services::hypr::Client;
    use serde_json::json;

    fn note(app: &str) -> Note {
        Note { app_name: app.into(), summary: "Ann".into(), body: "The code is 1234".into(), urgency: 1, ..Default::default() }
    }

    #[test]
    fn an_app_turned_off_shows_no_banner_but_what_matters_does() {
        let cfg = json!({"notifications": {"off": ["Chat", "org.shop.App"]}});
        let go = |n: &Note| route(n, &cfg, &Value::Null, &Now::default(), 0, true);
        assert_eq!(go(&note("chat")), Route::Quiet);
        assert_eq!(go(&Note { desktop_entry: "org.shop.app".into(), ..note("Shop") }), Route::Quiet);
        assert_eq!(go(&note("Mail")), Route::Banner);
        // (its calls and its cards in the island too)
        assert_eq!(go(&Note { category: "call.incoming".into(), ..note("Chat") }), Route::Quiet);
        assert_eq!(route(&note("Chat"), &json!({"notifications": {"off": ["Chat"]}, "island": {"events": ["notifications"]}}), &Value::Null, &Now::default(), 0, true), Route::Quiet);
        // critical ones always show
        assert_eq!(go(&Note { urgency: CRITICAL, ..note("Chat") }), Route::Banner);
    }

    #[test]
    fn the_low_battery_is_never_silenced() {
        let battery = Note { key: "battery".into(), app_icon: "battery-caution".into(), ..note("Tessera") };
        let all = Now { fullscreen: true, game: true, sharing: true, recording: true, mirroring: true };
        let cfg = json!({"notifications": {"off": ["tessera", "Bluetooth"], "quietWhile": ["fullscreen", "game", "sharing", "recording", "mirroring"]}});
        assert_eq!(route(&battery, &cfg, &Value::Null, &all, 0, true), Route::Banner);
        let headset = Note { key: "bt:x".into(), app_icon: "battery-caution".into(), ..note("Bluetooth") };
        assert_eq!(route(&headset, &cfg, &Value::Null, &all, 0, true), Route::Banner);
        assert!(offer(&battery, &json!({}), &all).is_none());
        // the shell itself has no "turn off"
        assert!(app_name(&note("Tessera")).is_none() && app_name(&note("")).is_none());
        assert!(!app_off(&note("Tessera"), &cfg));
    }

    #[test]
    fn quiet_only_for_what_you_chose_and_offered_once() {
        let film = Now { fullscreen: true, ..Default::default() };
        let n = note("Chat");
        assert_eq!(route(&n, &json!({}), &Value::Null, &film, 0, true), Route::Banner);
        assert_eq!(offer(&n, &json!({}), &film), Some("fullscreen"));
        assert_eq!(offer(&n, &json!({"notifications": {"quietOffered": ["fullscreen"]}}), &film), None);
        let on = json!({"notifications": {"quietWhile": ["fullscreen"]}});
        assert_eq!(route(&n, &on, &Value::Null, &film, 0, true), Route::Quiet);
        assert_eq!(route(&n, &on, &Value::Null, &Now::default(), 0, true), Route::Banner);
        assert_eq!(offer(&n, &on, &film), None);
        // sharing in full screen: sharing is asked about first
        assert_eq!(offer(&n, &json!({}), &Now { sharing: true, ..film }), Some("sharing"));
        assert!(SITUATIONS.iter().all(|(k, q)| question(k) == *q));
    }

    #[test]
    fn a_shared_display_hides_the_words() {
        assert!(display_shared(&json!({"count": 1, "window": false})));
        assert!(!display_shared(&json!({"count": 1, "window": true})) && !display_shared(&json!({"count": 0})) && !display_shared(&Value::Null));
        assert!(display_shared(&json!({"count": 2, "window": true})));
        let shared = Now { sharing: true, ..Default::default() };
        assert!(hide_text(&json!({}), &shared) && !hide_text(&json!({}), &Now::default()));
        assert!(!hide_text(&json!({"notifications": {"hideShared": false}}), &shared));
        assert!(hides(&note("Chat"), &json!({}), &shared) && !hides(&note("Tessera"), &json!({}), &shared));
        // (a recording is your own)
        assert!(!hide_text(&json!({}), &Now { recording: true, ..Default::default() }));
        let act = |id: &str, t: &str| Action { id: id.into(), text: t.into() };
        let n = Note { image: "/tmp/ann.png".into(), has_inline_reply: true, actions: vec![act("default", "Open"), act("copy", "Copy 1234")], ..note("Chat") };
        let h = hidden(&n);
        assert_eq!((h.app_name.as_str(), h.body.as_str(), h.image.as_str()), ("Chat", HIDDEN, ""));
        assert!(!h.summary.contains("Ann") && h.buttons().is_empty() && h.default_action().is_some() && !h.has_inline_reply);
    }

    #[test]
    fn full_screen_is_the_banners_display_and_not_maximized() {
        let mut s = Snapshot::default();
        s.active.insert("DP-1".into(), 1);
        s.active.insert("eDP-1".into(), 2);
        let mut c = Client { fullscreen: 2, ..Default::default() };
        c.workspace.id = 1;
        s.clients.push(c);
        assert!(fullscreen_on(&s, "DP-1") && !fullscreen_on(&s, "eDP-1") && !fullscreen_on(&s, "gone"));
        s.clients[0].fullscreen = 1;
        assert!(!fullscreen_on(&s, "DP-1"));
    }
}
