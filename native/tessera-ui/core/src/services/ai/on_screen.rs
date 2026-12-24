//! Whose windows a picture of the screen shows, and whether the picture (or
//! its text) may leave the computer: never with a private app in it
//! (private.rs), nor when that can't be told. The one copy (24 Dec), for
//! everything that takes the screen's picture: Circle to Search, the region
//! selector's Translate and Ask AI, the Lens shortcut, the assistant's look.
//! Asked before the picture and after it (`both`), as a window can come or
//! go meanwhile. A model on this computer can still be used.

use super::private::is_private;
use serde_json::Value;

/// x, y, width, height, in the display's own coordinates
pub type Area = (f32, f32, f32, f32);

/// The windows a display's picture can show: each one's app and place
/// ("" an app that doesn't say; None: can't tell)
pub type Apps = Option<Vec<(String, Area)>>;

/// Why nothing of an area may leave the computer
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kept {
    /// a private app's window is in it
    Private,
    /// it can't be told whose windows are
    Unsure,
}

impl Kept {
    /// To the person, the same words everywhere
    pub fn why(self) -> &'static str {
        match self {
            Kept::Private => "An app marked private is in this area, so nothing from it leaves this computer.",
            Kept::Unsure => "Tessera can't tell which apps are in this area, so nothing from it leaves this computer.",
        }
    }
}

/// The decision as one word, from the surface that took the picture to the host
pub fn word(k: Option<Kept>) -> &'static str {
    match k {
        None => "clear",
        Some(Kept::Private) => "private",
        Some(Kept::Unsure) => "unsure",
    }
}

/// `word` read back; anything else (none said) is Unsure
pub fn of_word(w: Option<&str>) -> Option<Kept> {
    match w {
        Some("clear") => None,
        Some("private") => Some(Kept::Private),
        _ => Some(Kept::Unsure),
    }
}

/// The windows a monitor's picture can show, from Hyprland's lists: each
/// one's app (its class, and the class it opened with when that differs; ""
/// when it has none) and place in the monitor's coordinates. Every showing
/// workspace's, whichever screen it's on (a floating window can hang over
/// the edge), and ones behind others too (see-through windows show them)
pub fn apps_on(monitors: &Value, clients: &Value, monitor: &str) -> Apps {
    let mons = monitors.as_array()?;
    let m = mons.iter().find(|m| m["name"].as_str() == Some(monitor))?;
    let (mx, my) = (m["x"].as_f64()?, m["y"].as_f64()?);
    let mut out = Vec::new();
    for c in clients.as_array()? {
        if c["mapped"].as_bool() == Some(false) || c["hidden"].as_bool() == Some(true) {
            continue;
        }
        let shown = c["pinned"].as_bool() == Some(true) || showing(mons, &c["workspace"])?;
        if !shown {
            continue;
        }
        let n = |v: &Value| v.as_f64();
        let r: Area = ((n(&c["at"][0])? - mx) as f32, (n(&c["at"][1])? - my) as f32, n(&c["size"][0])? as f32, n(&c["size"][1])? as f32);
        let (class, first) = (c["class"].as_str().unwrap_or("").trim(), c["initialClass"].as_str().unwrap_or("").trim());
        if !class.is_empty() || first.is_empty() {
            out.push((class.to_string(), r));
        }
        if !first.is_empty() && first != class {
            out.push((first.to_string(), r));
        }
    }
    Some(out)
}

/// Whether a window's workspace shows on any screen (None: it doesn't say
/// which it is). By number, and by name for the special ones: Hyprland 0.57
/// gives those (minimized windows, scratchpads) no number, and one such
/// window made every picture "can't tell" (24 Dec)
fn showing(mons: &[Value], ws: &Value) -> Option<bool> {
    let name = |w: &Value| w["name"].as_str().filter(|n| !n.is_empty()).map(str::to_string);
    let (id, called) = (ws["id"].as_i64().filter(|i| *i != 0), name(ws));
    if id.is_none() && called.is_none() {
        return None;
    }
    Some(mons.iter().any(|m| {
        [&m["activeWorkspace"], &m["specialWorkspace"]].into_iter().any(|w| (id.is_some() && w["id"].as_i64() == id) || (called.is_some() && name(w) == called))
    }))
}

/// The windows on this display now (asks Hyprland: not on the loop)
pub fn apps_now(output: &str) -> Apps {
    let j = |c: &str| crate::services::hypr::request(c).ok().and_then(|s| serde_json::from_str::<Value>(&s).ok());
    apps_on(&j("j/monitors")?, &j("j/clients")?, output)
}

/// What was there before the picture and after it
pub fn both(before: Apps, after: Apps) -> Apps {
    before.zip(after).map(|(mut a, b)| {
        a.extend(b);
        a
    })
}

/// The apps with a window in an area ("" one that doesn't say)
fn apps_in(apps: &[(String, Area)], r: Area) -> impl Iterator<Item = &str> {
    apps.iter().filter(move |(_, w)| w.0 < r.0 + r.2 && r.0 < w.0 + w.2 && w.1 < r.1 + r.3 && r.1 < w.1 + w.3).map(|(n, _)| n.as_str())
}

/// Why nothing of an area may leave the computer (None: it may)
pub fn kept_here(cfg: &Value, apps: &Apps, area: Area) -> Option<Kept> {
    let Some(apps) = apps else { return Some(Kept::Unsure) };
    let mut unsure = false;
    for app in apps_in(apps, area) {
        if is_private(cfg, app) {
            return Some(Kept::Private);
        }
        unsure |= app.is_empty();
    }
    unsure.then_some(Kept::Unsure)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn an_area_with_a_private_app_stays_here() {
        let cfg = json!({"ai": {"privateApps": ["Signal"]}});
        let at = |x: f32| (x, 0.0, 100.0, 100.0);
        let apps: Apps = Some(vec![("firefox".into(), at(0.0)), ("org.keepassxc.KeePassXC".into(), at(100.0)), ("signal".into(), at(200.0)), (String::new(), at(300.0))]);
        assert_eq!(kept_here(&cfg, &apps, (10.0, 10.0, 50.0, 50.0)), None);
        // beside the browser, partly in the area
        assert_eq!(kept_here(&cfg, &apps, (60.0, 10.0, 50.0, 50.0)), Some(Kept::Private));
        assert_eq!(kept_here(&cfg, &apps, (210.0, 10.0, 50.0, 50.0)), Some(Kept::Private));
        // a window that doesn't say whose it is, and no list at all
        assert_eq!(kept_here(&cfg, &apps, (310.0, 10.0, 50.0, 50.0)), Some(Kept::Unsure));
        assert_eq!(kept_here(&cfg, &None, at(0.0)), Some(Kept::Unsure));
        // (the bare desktop)
        assert_eq!(kept_here(&cfg, &Some(Vec::new()), at(0.0)), None);
    }

    #[test]
    fn one_that_came_or_went_meanwhile_counts() {
        let w = |n: &str| vec![(n.to_string(), (0.0, 0.0, 10.0, 10.0))];
        let area = (0.0, 0.0, 5.0, 5.0);
        assert_eq!(kept_here(&json!({}), &both(Some(w("firefox")), Some(w("bitwarden"))), area), Some(Kept::Private));
        assert_eq!(kept_here(&json!({}), &both(Some(w("bitwarden")), Some(w("firefox"))), area), Some(Kept::Private));
        assert_eq!(both(Some(w("firefox")), None), None);
        assert_eq!(both(None, Some(w("firefox"))), None);
    }

    #[test]
    fn the_decision_survives_the_way_to_the_host() {
        for k in [None, Some(Kept::Private), Some(Kept::Unsure)] {
            assert_eq!(of_word(Some(word(k))), k);
        }
        assert_eq!(of_word(None), Some(Kept::Unsure));
        assert_eq!(of_word(Some("")), Some(Kept::Unsure));
    }

    #[test]
    fn special_workspaces_have_only_a_name() {
        let on = |special: Value, ws: Value| {
            let mons = json!([{"name": "eDP-1", "x": 0, "y": 0, "activeWorkspace": {"id": 6, "name": "6", "type": "normal"}, "specialWorkspace": special}]);
            let clients = json!([
                {"class": "firefox", "at": [0, 0], "size": [500, 800], "workspace": {"id": 6, "name": "6", "type": "normal"}},
                {"class": "signal", "at": [0, 0], "size": [500, 800], "workspace": ws}
            ]);
            apps_on(&mons, &clients, "eDP-1").map(|a| a.len())
        };
        let minimized = json!({"address": "special:minimized", "name": "special:minimized", "type": "special"});
        // put away: it isn't in the picture, and the rest still counts
        assert_eq!(on(json!({"address": "", "type": "", "name": ""}), minimized.clone()), Some(1));
        // that workspace shows over the screen: it is
        assert_eq!(on(minimized.clone(), minimized), Some(2));
        // nothing says where it is
        assert_eq!(on(json!({"name": ""}), json!({"name": ""})), None);
    }

    #[test]
    fn every_app_in_the_area() {
        let mons = json!([
            {"name": "DP-1", "id": 0, "x": 0, "y": 0, "activeWorkspace": {"id": 1}, "specialWorkspace": {"id": -98}},
            {"name": "DP-2", "id": 1, "x": 1000, "y": 0, "activeWorkspace": {"id": 2}, "specialWorkspace": {"id": 0}}
        ]);
        let clients = json!([
            {"class": "firefox", "initialClass": "firefox", "at": [0, 0], "size": [500, 800], "workspace": {"id": 1}},
            {"class": "KeePassXC", "at": [500, 0], "size": [500, 800], "workspace": {"id": 1}},
            {"class": "signal", "at": [100, 100], "size": [50, 50], "workspace": {"id": -98}},
            {"class": "other", "at": [0, 0], "size": [500, 800], "workspace": {"id": 7}},
            {"class": "over", "initialClass": "edge", "at": [900, 700], "size": [300, 100], "workspace": {"id": 2}}
        ]);
        let a = apps_on(&mons, &clients, "DP-1").unwrap();
        let of = |r: Area| apps_in(&a, r).map(str::to_string).collect::<Vec<_>>();
        assert_eq!(of((200.0, 200.0, 100.0, 100.0)), vec!["firefox"]);
        assert_eq!(of((450.0, 200.0, 100.0, 100.0)), vec!["firefox", "KeePassXC"]);
        assert_eq!(of((90.0, 90.0, 20.0, 20.0)), vec!["firefox", "signal"]);
        assert_eq!(of((950.0, 750.0, 40.0, 40.0)), vec!["KeePassXC", "over", "edge"]);
        // (in the other screen's own coordinates)
        let b = apps_on(&mons, &clients, "DP-2").unwrap();
        assert_eq!(apps_in(&b, (0.0, 750.0, 10.0, 10.0)).collect::<Vec<_>>(), vec!["over", "edge"]);
        // can't tell
        assert!(apps_on(&mons, &clients, "HDMI-A-1").is_none());
        assert!(apps_on(&Value::Null, &clients, "DP-1").is_none() && apps_on(&mons, &Value::Null, "DP-1").is_none());
        assert!(apps_on(&mons, &json!([{"class": "x", "workspace": {"id": 1}}]), "DP-1").is_none());
    }
}
