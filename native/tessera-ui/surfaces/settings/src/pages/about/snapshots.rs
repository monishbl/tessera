//! Snapshots (update/snapshots, Rust only): what you can go back to, newest
//! first, by day. The system's snapshots (Snapper's or Timeshift's,
//! tessera_core::snapshots: read only, each pacman run's pair as one entry)
//! and Tessera's own settings as they were (tessera_core::settings_history).
//!
//! The system's are only listed here: going back to one is Btrfs
//! Assistant's (Restore with Btrfs Assistant, the same hand-off as "Started
//! from snapshot N"), never a rollback from this page. The settings' copies
//! restore here, the settings as they are kept first, with Undo.

use super::super::super::model::{Action, Ctx, Page, Row};
use super::{b, feed, s};
use serde_json::{json, Value};
use tessera_core::{settings_history as hist, snapshots as snaps};

/// The system's snapshots shown before "Show older"
const FIRST: usize = 40;

/// The system's list, as you, else through the root helper when that's
/// quiet (an administrator here); {"state": got|root|none|failed, …}
fn load(with_helper: bool) -> Value {
    let mut l = if with_helper { snaps::load_with_helper() } else { snaps::load_as_user() };
    if !with_helper && matches!(l, snaps::Listing::NeedsRoot(_)) && snaps::helper_quiet() {
        l = snaps::load_with_helper();
    }
    match l {
        snaps::Listing::Got(tool, list) => {
            let entries: Vec<Value> = snaps::entries(&tool, &list)
                .into_iter()
                .map(|e| json!({"day": e.day, "hm": e.hm.map(|(h, m)| h as i64 * 60 + m as i64), "title": e.title, "detail": e.detail, "important": e.important, "number": e.number}))
                .collect();
            json!({"state": "got", "tool": tool, "entries": entries})
        }
        snaps::Listing::NeedsRoot(tool) => json!({"state": "root", "tool": tool}),
        snaps::Listing::NoTool => json!({"state": "none"}),
        snaps::Listing::Failed(why) => json!({"state": "failed", "error": why}),
    }
}

/// The settings' copies, newest first
fn copies() -> Value {
    let current = match tessera_core::cfgfile::config_value() {
        Value::Object(m) => m,
        _ => Default::default(),
    };
    let list: Vec<Value> = hist::entries_at(&hist::dir(), &current)
        .into_iter()
        .map(|(c, sections, n)| {
            let day = tessera_core::util::strftime("%Y-%m-%d", c.at);
            let hm = tessera_core::util::strftime("%H:%M", c.at);
            json!({"id": c.id, "day": day, "hm": hm, "sections": sections, "count": n})
        })
        .collect();
    Value::Array(list)
}

/// "06:30" as minutes since midnight
fn minutes(hm: &str) -> Option<i64> {
    let (h, m) = hm.split_once(':')?;
    Some(h.parse::<i64>().ok()? * 60 + m.parse::<i64>().ok()?)
}

/// A section's name as the page says it ("dock" → "Dock", "appearance" → "Appearance")
fn section_name(k: &str) -> String {
    let mut c = k.chars();
    match c.next() {
        Some(f) => f.to_uppercase().collect::<String>() + c.as_str(),
        None => String::new(),
    }
}

/// What changed after a copy, in words
pub fn changed_words(sections: &[String], count: i64) -> String {
    if sections.is_empty() || count == 0 {
        return "The same as your settings now.".into();
    }
    let names: Vec<String> = sections.iter().take(3).map(|x| section_name(x)).collect();
    let more = if sections.len() > 3 { format!(" and {} more", sections.len() - 3) } else { String::new() };
    format!("Since then, {} {} changed: {}{more}.", count, if count == 1 { "setting" } else { "settings" }, names.join(", "))
}

/// The answers that came in since the page was last built
fn take_answers(cx: &mut Ctx) {
    if let Some(out) = cx.local.remove("about.hist.restored") {
        cx.local.remove("about.hist");
        if out["ok"] != true {
            cx.toast(s(&out["error"]), None);
        } else {
            let before = s(&out["undo"]);
            let undo: Action = super::action(move |cx, _| {
                let id = before.clone();
                cx.spawn("about.hist.undone", move || answer(hist::restore(&id, false)));
            });
            let has_undo = !s(&out["undo"]).is_empty();
            cx.toast("Settings restored", if has_undo { Some(undo) } else { None });
        }
    }
    if let Some(out) = cx.local.remove("about.hist.undone") {
        cx.local.remove("about.hist");
        cx.toast(if out["ok"] == true { "Your settings are back as they were".to_string() } else { s(&out["error"]) }, None);
    }
}

fn answer(r: Result<Option<String>, String>) -> Value {
    match r {
        Ok(undo) => json!({"ok": true, "undo": undo.unwrap_or_default()}),
        Err(e) => json!({"ok": false, "error": e}),
    }
}

pub fn page(cx: &mut Ctx, p: &mut Page) {
    p.title = "Snapshots".into();
    take_answers(cx);
    let h24 = cx.clock24();
    let today = tessera_core::util::now("%Y-%m-%d");
    let snap = &feed(cx)["upd"]["snap"];
    let assistant = b(&snap["assistant"]);
    let installing = b(&feed(cx)["needsInstalling"]);
    let list = cx.once("about.snaps", || load(false));
    let loading = list.is_null() || cx.local_b("about.snaps.busy");
    let state = s(&list["state"]);

    // Going back: Btrfs Assistant's, never this page's
    let open = cx.on(move |cx, _| {
        if assistant {
            cx.ask("about", "bs.openAssistant", Value::Null);
        } else {
            cx.ask("about", "needs.install", json!(["btrfs-assistant"]));
        }
    });
    let refresh = cx.on(|cx, _| {
        cx.local.remove("about.snaps");
        cx.local.remove("about.hist");
    });
    let g = p.group("");
    g.footer("Tessera only lists the system's snapshots. To go back to one, restore it in Btrfs Assistant, then restart. Your files in your home folder aren't changed by a restore.");
    g.row(
        Row::new("Restore with Btrfs Assistant")
            .detail("Pick the snapshot under Snapper, then Restore.")
            .icon("arrow-counter-clockwise")
            .button(if assistant { "Open" } else if installing { "Installing…" } else { "Install" }, open)
            .busy(!assistant && installing)
            .enabled(assistant || !installing)
            .visible(state != "none" || assistant),
    );
    g.row(Row::new("Check again").detail("Snapshots taken since the page opened.").button("Refresh", refresh).enabled(!loading).visible(!loading));

    // The system's snapshots, by day
    match state.as_str() {
        _ if loading => {
            p.group("System").row(Row::new("Reading the snapshots…").spinner());
        }
        "none" => {
            p.group("System").row(Row::text("No snapshot tool is set up (Snapper, or Timeshift on Btrfs), so there are no system snapshots."));
        }
        "failed" => {
            p.group("System").row(Row::new("The snapshots couldn't be listed").detail(s(&list["error"])).tone(2));
        }
        "root" => {
            let ask = cx.on(|cx, _| {
                cx.local.remove("about.snaps");
                cx.spawn("about.snaps", || load(true));
            });
            let tool = if s(&list["tool"]) == "timeshift" { "Timeshift" } else { "Snapper" };
            p.group("System").row(
                Row::new("Show the system's snapshots")
                    .detail(format!("{tool} lists them only for an administrator. It asks for your password; nothing is changed."))
                    .button("Show", ask),
            );
        }
        _ => {
            let entries = list["entries"].as_array().cloned().unwrap_or_default();
            if entries.is_empty() {
                p.group("System").row(Row::text("There are no system snapshots yet. One is taken before each update."));
            }
            let all = cx.local_b("about.snaps.all");
            let shown = if all { entries.len() } else { entries.len().min(FIRST) };
            let mut day = None::<String>;
            for e in &entries[..shown] {
                let d = s(&e["day"]);
                if day.as_deref() != Some(d.as_str()) {
                    p.group(snaps::day_heading(&d, &today));
                    day = Some(d);
                }
                let at = e["hm"].as_i64().map(|m| super::super::look::appearance::hm(m, h24)).unwrap_or_default();
                let r = Row::new(s(&e["title"])).detail(s(&e["detail"])).value(at);
                p.blocks.last_mut().expect("a day's group").row(r);
            }
            if shown < entries.len() {
                let more = cx.on(|cx, _| cx.local_set("about.snaps.all", true));
                p.group("").row(Row::new(format!("{} older", entries.len() - shown)).button("Show older", more));
            }
        }
    }

    // Tessera's settings as they were
    let copies_v = cx.once("about.hist", copies);
    let g = p.group("Tessera settings");
    g.footer("Before your settings change, Tessera keeps a copy, at most one every 10 minutes (sooner for a big change); the last 20. Restore keeps your settings now first, so Undo brings them back.");
    let list = copies_v.as_array().cloned().unwrap_or_default();
    if list.is_empty() {
        g.row(Row::text(if copies_v.is_null() { "Reading…" } else { "No copies yet. One is kept the next time a setting changes." }));
    }
    let busy = cx.local_b("about.hist.restored.busy") || cx.local_b("about.hist.undone.busy");
    for c in &list {
        let id = s(&c["id"]);
        let at = minutes(&s(&c["hm"])).map(|m| super::super::look::appearance::hm(m, h24)).unwrap_or_default();
        let sections: Vec<String> = super::strings(&c["sections"]);
        let restore = cx.on(move |cx, _| {
            if cx.confirmed(&format!("hist.{id}"), "Press Restore again to put these settings back") {
                let id = id.clone();
                cx.spawn("about.hist.restored", move || answer(hist::restore(&id, true)));
            }
        });
        let same = sections.is_empty();
        g.row(
            Row::new(format!("{}, {at}", snaps::day_heading(&s(&c["day"]), &today)))
                .detail(changed_words(&sections, c["count"].as_i64().unwrap_or(0)))
                .button("Restore", restore)
                .busy(busy)
                .enabled(!busy && !same),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_changed_in_words() {
        assert_eq!(changed_words(&[], 0), "The same as your settings now.");
        assert_eq!(changed_words(&["dock".into()], 1), "Since then, 1 setting changed: Dock.");
        let many: Vec<String> = ["appearance", "bar", "dock", "lock", "sound"].iter().map(|x| x.to_string()).collect();
        assert_eq!(changed_words(&many, 12), "Since then, 12 settings changed: Appearance, Bar, Dock and 2 more.");
        assert_eq!(minutes("09:05"), Some(545));
        assert_eq!(minutes("x"), None);
    }
}
