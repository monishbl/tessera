//! Focus (pages/focus.qml): the modes, what each lets through, what it
//! changes and when it turns on by itself. The modes are the shell's
//! (services/Focus.qml, focus.json): they come in the feed
//! (`feed.notify.focus`), and every change goes back to it (`setMode`,
//! `addMode`, `removeMode`, `restoreMode`). Allowed apps are picked from
//! the installed ones (as AI → Privacy's list: each app kept as its
//! desktop id and its name, the two a notification can say); a mode's
//! `triggers` (full screen, Game Mode, a Wi-Fi network) turn it on by itself.

use super::super::super::model::{btn, Ctx, Opt, Page, Row};
use super::{feed, fmt_time, place};
use serde_json::{json, Value};
use tessera_core::services::ai::private;

const ICONS: [&str; 12] = ["moon", "briefcase", "user", "bed", "book-open", "barbell", "car", "game-controller", "heart", "music-notes", "code", "coffee"];
const DAYS: [&str; 7] = ["S", "M", "T", "W", "T", "F", "S"];
const DAY_NAMES: [&str; 7] = ["Sunday", "Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday"];

/// "22:30" or "7:05": a time Focus takes (/^\d{1,2}:\d{2}$/, and a real
/// time of day: 29:75 isn't)
pub fn is_time(t: &str) -> bool {
    let Some((h, m)) = t.split_once(':') else { return false };
    (1..=2).contains(&h.len())
        && m.len() == 2
        && h.chars().all(|c| c.is_ascii_digit())
        && m.chars().all(|c| c.is_ascii_digit())
        && h.parse::<u32>().is_ok_and(|h| h < 24)
        && m.parse::<u32>().is_ok_and(|m| m < 60)
}

/// The days with `d` switched, in order
pub fn toggle_day(days: &[i64], d: i64) -> Vec<i64> {
    let mut out: Vec<i64> = days.iter().copied().filter(|x| *x != d).collect();
    if out.len() == days.len() {
        out.push(d);
    }
    out.sort();
    out
}

/// A mode's allowed apps (allowApps: names or desktop ids, any case)
pub fn allowed(mode: &Value) -> Vec<String> {
    mode["allowApps"].as_array().map(|a| a.iter().filter_map(Value::as_str).map(String::from).collect()).unwrap_or_default()
}

/// A mode's triggers with one changed (the rest kept)
pub fn with_trigger(mode: &Value, key: &str, v: Value) -> Value {
    let mut t = if mode["triggers"].is_object() { mode["triggers"].clone() } else { json!({}) };
    t[key] = v;
    t
}

/// Change a mode (Focus.setMode)
fn patch(cx: &mut Ctx, id: &str, p: Value) {
    cx.ask("notify", "setMode", json!([id, p]));
}

/// Change a mode's schedule, keeping the rest of it (Object.assign)
fn sched(cx: &mut Ctx, id: &str, sch: &Value, p: Value) {
    let mut s = if sch.is_object() { sch.clone() } else { json!({}) };
    if let (Some(o), Some(q)) = (s.as_object_mut(), p.as_object()) {
        for (k, v) in q {
            o.insert(k.clone(), v.clone());
        }
    }
    cx.ask("notify", "setMode", json!([id, { "schedule": s }]));
}

fn now_ms() -> i64 {
    crate::util::now_ms()
}

pub fn focus(cx: &mut Ctx, p: &mut Page) {
    let f = feed(cx)["focus"].clone();
    let modes: Vec<Value> = f["modes"].as_array().cloned().unwrap_or_default();
    let active = f["active"].as_str().unwrap_or("").to_string();
    let status = f["statusText"].as_str().unwrap_or("").to_string();
    let h24 = cx.clock24();

    // A mode just added is the one shown (the shell said its id)
    let added = f["added"].as_str().unwrap_or("").to_string();
    if !added.is_empty() && cx.local_s("focus.addedSeen") != added {
        cx.local_set("focus.addedSeen", added.clone());
        cx.local_set("focus.selected", added);
    }
    let first = modes.first().and_then(|m| m["id"].as_str()).unwrap_or("").to_string();
    let mut selected = cx.local_s("focus.selected");
    if selected.is_empty() || !modes.iter().any(|m| m["id"].as_str() == Some(selected.as_str())) {
        selected = first;
    }
    let mode = modes.iter().find(|m| m["id"].as_str() == Some(selected.as_str())).cloned();

    // The modes, then Add a mode
    let n = modes.len();
    let mut rows = Vec::new();
    for (i, m) in modes.iter().enumerate() {
        let id = m["id"].as_str().unwrap_or("").to_string();
        let sch = &m["schedule"];
        let when = if sch["enabled"].as_bool().unwrap_or(false) {
            format!("Scheduled {}–{}", fmt_time(sch["from"].as_str().unwrap_or(""), h24), fmt_time(sch["to"].as_str().unwrap_or(""), h24))
        } else {
            "Manual".into()
        };
        let detail = if active == id { format!("{status} · {when}") } else { when };
        let pick = {
            let id = id.clone();
            cx.on(move |cx, _| cx.local_set("focus.selected", id.clone()))
        };
        let mut r = Row::custom("notify", "item").id(pick).icon(m["icon"].as_str().unwrap_or("circle"));
        r.label = m["name"].as_str().unwrap_or("").to_string();
        r.detail = detail;
        r.on = selected == id;
        r.index = place(i == 0, false);
        r.from = 44.0;
        r.to = 56.0;
        let _ = n;
        rows.push(r);
    }
    let add = cx.on(|cx, a| {
        let t = a.s.trim();
        if a.i == 1 && !t.is_empty() {
            cx.ask("notify", "addMode", json!([t]));
        }
    });
    rows.push(Row::new("Add a mode").ctl("notify", "entry", add).placeholder("Name, then Enter").width(200.0));
    let g = p.group("");
    g.footer("Click a mode to edit it. Turn modes on from Quick Settings or the menu bar.");
    for r in rows {
        g.row(r);
    }

    // Undo for a deleted mode (8 s)
    let removed = cx.local.get("focus.removed").cloned().unwrap_or(Value::Null);
    let at = cx.local.get("focus.removedAt").and_then(Value::as_i64).unwrap_or(0);
    if removed.is_object() && now_ms() - at < 8000 {
        let r2 = removed.clone();
        let undo = cx.on(move |cx, _| {
            cx.ask("notify", "restoreMode", json!([r2.clone()]));
            cx.local_set("focus.selected", r2["id"].as_str().unwrap_or("").to_string());
            cx.local.remove("focus.removed");
        });
        p.group("").row(Row::new(format!("Deleted “{}”", removed["name"].as_str().unwrap_or(""))).button("Undo", undo).text_link());
    }

    let Some(mode) = mode else { return };
    let mid = mode["id"].as_str().unwrap_or("").to_string();
    let sch = mode["schedule"].clone();

    let name = {
        let id = mid.clone();
        cx.on(move |cx, a| {
            let t = a.s.trim();
            if a.i == 1 && !t.is_empty() {
                patch(cx, &id, json!({ "name": t }));
            }
        })
    };
    let icon_now = mode["icon"].as_str().unwrap_or("").to_string();
    let icons: Vec<Opt> = ICONS.iter().map(|i| Opt::new(*i).icon(i).on(icon_now == *i)).collect();
    let icon = {
        let id = mid.clone();
        cx.on(move |cx, a| {
            if let Some(i) = ICONS.get(a.i.max(0) as usize) {
                patch(cx, &id, json!({ "icon": i }));
            }
        })
    };
    let wall = {
        let id = mid.clone();
        cx.on(move |cx, a| {
            if a.i == 1 {
                let home = std::env::var("HOME").unwrap_or_default();
                let t = a.s.trim();
                let w = match t.strip_prefix('~') {
                    Some(rest) => format!("{home}{rest}"),
                    None => t.to_string(),
                };
                patch(cx, &id, json!({ "wallpaper": w }));
            }
        })
    };
    let looks = ["", "light", "dark"];
    let look = {
        let id = mid.clone();
        cx.on(move |cx, a| {
            if let Some(v) = looks.get(a.i.max(0) as usize) {
                patch(cx, &id, json!({ "appearance": v }));
            }
        })
    };
    let scheduled = sch["enabled"].as_bool().unwrap_or(false);
    let st = {
        let (id, s) = (mid.clone(), sch.clone());
        cx.on(move |cx, _| sched(cx, &id, &s, json!({ "enabled": !scheduled })))
    };
    let time_at = |cx: &mut Ctx, key: &'static str| {
        let (id, s) = (mid.clone(), sch.clone());
        cx.on(move |cx, a| {
            let t = a.s.trim();
            if a.i == 1 && is_time(t) && s[key].as_str() != Some(t) {
                let mut o = serde_json::Map::new();
                o.insert(key.to_string(), Value::from(t));
                sched(cx, &id, &s, Value::Object(o));
            }
        })
    };
    let from = time_at(cx, "from");
    let to = time_at(cx, "to");
    let days: Vec<i64> = sch["days"].as_array().map(|a| a.iter().filter_map(Value::as_i64).collect()).unwrap_or_default();
    let day_chips: Vec<Opt> = DAYS.iter().enumerate().map(|(i, d)| Opt::new(*d).detail(DAY_NAMES[i]).on(days.contains(&(i as i64)))).collect();
    let day = {
        let (id, s, days) = (mid.clone(), sch.clone(), days.clone());
        cx.on(move |cx, a| sched(cx, &id, &s, json!({ "days": toggle_day(&days, a.i as i64) })))
    };
    let delete = {
        let m = mode.clone();
        cx.on(move |cx, _| {
            cx.local_set("focus.removed", m.clone());
            cx.local_set("focus.removedAt", now_ms());
            cx.local.remove("focus.selected");
            cx.ask("notify", "removeMode", json!([m["id"].clone()]));
            // (the Undo goes after 8 s)
            let key = format!("focus.undoTick.{}", now_ms());
            cx.spawn(&key, || {
                std::thread::sleep(std::time::Duration::from_millis(8100));
                Value::Null
            });
        })
    };
    let appearance = mode["appearance"].as_str().unwrap_or("").to_string();

    let mut icon_row = Row::new("Icon").ctl("notify", "icons", icon);
    icon_row.opts = icons;
    let mut days_row = Row::new("Days").visible(scheduled).ctl("notify", "days", day);
    days_row.opts = day_chips;
    p.group(mode["name"].as_str().unwrap_or(""))
        .row(Row::new("Name").field(mode["name"].as_str().unwrap_or(""), "", name).width(200.0))
        .row(icon_row)
        .row(Row::new("Wallpaper").detail("Shown while the mode is on; yours comes back afterwards.").field(mode["wallpaper"].as_str().unwrap_or(""), "No change", wall).width(220.0))
        .row(Row::new("Appearance").segmented(&["No change", "Light", "Dark"], super::idx(&looks, &appearance), look).width(240.0))
        .row(Row::new("Schedule").detail("Turns on and off by itself at these times.").switch(scheduled, st))
        .row(Row::new("From").visible(scheduled).detail("24-hour time, e.g. 22:30").field(sch["from"].as_str().unwrap_or(""), "", from).width(90.0))
        .row(Row::new("To").visible(scheduled).field(sch["to"].as_str().unwrap_or(""), "", to).width(90.0))
        .row(days_row)
        .row(Row::new("Delete this mode").visible(mid != "dnd").button("Delete", delete).danger_link());

    allowed_apps(cx, p, &mode);
    triggers(cx, p, &mode);
}

/// Allowed apps: the mode's, each with Remove, then Find an app
fn allowed_apps(cx: &mut Ctx, p: &mut Page, mode: &Value) {
    cx.want("apps");
    let mid = mode["id"].as_str().unwrap_or("").to_string();
    let list = allowed(mode);
    let shell = cx.shell;
    let apps = shell.get::<crate::services::apps::Apps>();
    let name_of = |e: &str| apps.and_then(|a| a.by_id(e).or_else(|| a.entry_for(e))).map(|x| x.name.clone());
    let mut rows = Vec::new();
    for l in super::super::ai::privacy::grouped(&list, name_of) {
        let (id, gone) = (mid.clone(), l.entries.clone());
        let remove = cx.on(move |cx, _| {
            let now = private::removed(&allowed(&mode_now(cx, &id)), &gone);
            patch(cx, &id, json!({ "allowApps": now }));
        });
        rows.push(Row::new(l.name.clone()).buttons(vec![btn("Remove")], remove));
    }
    // Find one among the installed apps (by its name or id)
    let q = cx.local_s("focus.appq");
    let known: Vec<(String, String)> = apps.map(|a| a.entries.iter().filter(|e| !e.no_display && !e.id.is_empty()).map(|e| (e.id.clone(), e.name.clone())).collect()).unwrap_or_default();
    let found = super::super::ai::privacy::matches(&known, &q, &list, 6);
    let add = |cx: &mut Ctx, id: &str, entries: Vec<String>| {
        let now = private::added(&allowed(&mode_now(cx, id)), &entries);
        patch(cx, id, json!({ "allowApps": now }));
        cx.local_set("focus.appq", "");
    };
    let first = found.first().cloned();
    let enter = {
        let id = mid.clone();
        super::super::accounts::action(move |cx, a| {
            let entries = match &first {
                Some((app, name)) => private::entries_for(app, name),
                None => private::entries_for(a.s.trim(), ""),
            };
            if !entries.is_empty() {
                add(cx, &id, entries);
            }
        })
    };
    rows.push(super::super::accounts::field(cx, "focus.appq", "Add an app", "Calendar, Slack…", 220.0, false, Some(enter)).detail("Type its name, then pick it"));
    for (app, name) in &found {
        let (id, entries) = (mid.clone(), private::entries_for(app, name));
        let pick = cx.on(move |cx, _| add(cx, &id, entries.clone()));
        rows.push(Row::new(name.clone()).buttons(vec![btn("Allow")], pick));
    }
    let g = p.group("Allowed apps");
    g.footer("Their banners still show while this mode is on. Urgent alerts always do.");
    if list.is_empty() {
        g.row(Row::text("None yet: every banner waits in Notification Center."));
    }
    for r in rows {
        g.row(r);
    }
}

/// The mode as the feed has it now (a button pressed after another change)
fn mode_now(cx: &Ctx, id: &str) -> Value {
    feed(cx)["focus"]["modes"].as_array().and_then(|a| a.iter().find(|m| m["id"].as_str() == Some(id)).cloned()).unwrap_or(Value::Null)
}

/// Turn on automatically: full screen, Game Mode, a Wi-Fi network
fn triggers(cx: &mut Ctx, p: &mut Page, mode: &Value) {
    let mid = mode["id"].as_str().unwrap_or("").to_string();
    let t = &mode["triggers"];
    let flip = |cx: &mut Ctx, key: &'static str, on: bool| {
        let id = mid.clone();
        cx.on(move |cx, _| {
            let m = mode_now(cx, &id);
            patch(cx, &id, json!({ "triggers": with_trigger(&m, key, json!(!on)) }));
        })
    };
    let full = t["fullscreen"].as_bool().unwrap_or(false);
    let game = t["gameMode"].as_bool().unwrap_or(false);
    let fs = flip(cx, "fullscreen", full);
    let gm = flip(cx, "gameMode", game);
    let wifi = {
        let id = mid.clone();
        cx.on(move |cx, a| {
            let v = a.s.trim().to_string();
            let m = mode_now(cx, &id);
            if a.i == 1 && m["triggers"]["ssid"].as_str().unwrap_or("") != v {
                patch(cx, &id, json!({ "triggers": with_trigger(&m, "ssid", json!(v)) }));
            }
        })
    };
    cx.want("status");
    let now = cx.shell.get::<crate::services::status::Wifi>().map(|w| w.ssid.clone()).unwrap_or_default();
    let hint = if now.is_empty() { "Its name exactly; empty for none".to_string() } else { format!("Its name exactly; now: {now}") };
    p.group("Turn on automatically")
        .footer("It turns off again when that ends. A mode you turn on or off yourself stays as you left it.")
        .row(Row::new("When an app is full screen").detail("Games, videos, presentations").switch(full, fs))
        .row(Row::new("During Game Mode").switch(game, gm))
        .row(Row::new("On a Wi-Fi network").detail(hint).field(t["ssid"].as_str().unwrap_or(""), "None", wifi).width(200.0));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn times_days_and_apps() {
        assert!(is_time("22:30") && is_time("7:05"));
        assert!(!is_time("7:5") && !is_time("123:00") && !is_time("ab:cd") && !is_time("22"));
        assert!(!is_time("29:75") && !is_time("99:99") && !is_time("24:00") && !is_time("12:60"));
        assert!(is_time("0:00") && is_time("23:59"));
        assert_eq!(toggle_day(&[1, 3], 2), vec![1, 2, 3]);
        assert_eq!(toggle_day(&[1, 2, 3], 2), vec![1, 3]);
    }

    #[test]
    fn allowed_apps_and_triggers_keep_the_rest() {
        let m = json!({"id": "work", "allowApps": ["Slack", "org.gnome.Calendar", 3], "triggers": {"gameMode": true, "ssid": "Office"}});
        assert_eq!(allowed(&m), vec!["Slack".to_string(), "org.gnome.Calendar".to_string()]);
        assert!(allowed(&json!({})).is_empty());
        let t = with_trigger(&m, "fullscreen", json!(true));
        assert_eq!(t, json!({"gameMode": true, "ssid": "Office", "fullscreen": true}));
        assert_eq!(with_trigger(&json!({}), "ssid", json!("Cafe")), json!({"ssid": "Cafe"}));
        // (picked apps stay in allowApps' own format: plain strings, as before)
        let now = private::added(&allowed(&m), &private::entries_for("com.slack.Slack", "Slack"));
        assert_eq!(now, vec!["Slack".to_string(), "org.gnome.Calendar".to_string(), "com.slack.Slack".to_string()]);
    }
}
