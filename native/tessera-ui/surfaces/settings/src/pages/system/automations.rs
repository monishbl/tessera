//! Automations (Rust only): Shortcuts-style rules, "when this happens, do
//! that". The rules are tessera_core::automations (the file
//! ~/.config/tessera/automations.json, its schema, the sentences); this page
//! lists them (on/off, Run now, the last run), builds and edits one (a
//! trigger, conditions, actions) and offers three templates. It writes the
//! file itself and tells the engine (host-shell's automations.rs:
//! `automations.reload`, `automations.run`); the engine's side comes back
//! as `cx.feed["automations"]`: each rule's last run, commands waiting to be
//! allowed, whether they're paused.

use super::super::super::model::{Ctx, Opt, Page, Row};
use serde_json::{json, Value};
use tessera_core::automations::{self as auto, Book};

fn feed<'a>(cx: &'a Ctx) -> &'a Value {
    &cx.feed["automations"]
}

/// Write the rules and tell the engine
fn store(cx: &mut Ctx, b: &Book) {
    match auto::save(b) {
        Ok(()) => crate::shell::ask("automations.reload", json!([])),
        Err(e) => cx.toast(format!("Couldn't save your automations ({})", e.to_string().split(" (os").next().unwrap_or("")), None),
    }
}

fn change(cx: &mut Ctx, f: impl FnOnce(&mut Book)) {
    let mut b = auto::load();
    if b.broken {
        // (kept aside as automations.json.broken before it's written over)
        b = Book::default();
    }
    f(&mut b);
    store(cx, &b);
}

fn draft(cx: &Ctx) -> Value {
    cx.local.get("au.draft").cloned().unwrap_or(Value::Null)
}

/// Change the rule being edited
fn edit(cx: &mut Ctx, f: impl FnOnce(&mut Value)) {
    let mut d = draft(cx);
    // (saved or gone meanwhile: a field left late has nothing to change)
    if !d.is_object() {
        return;
    }
    f(&mut d);
    cx.local_set("au.draft", d);
    cx.local.remove("au.error");
}

fn open_editor(cx: &mut Ctx, rule: Value) {
    cx.local_set("au.draft", rule);
    cx.local_set("au.view", "edit");
    cx.local.remove("au.error");
}

fn when_text(cx: &Ctx, ms: i64) -> String {
    let secs = ms / 1000;
    let now = crate::util::now_ms() / 1000;
    let clock = if cx.clock24() { "%H:%M" } else { "%-I:%M %p" };
    if crate::util::local_day(secs) == crate::util::local_day(now) {
        format!("Today {}", crate::util::strftime(clock, secs))
    } else {
        crate::util::strftime(&format!("%-d %b, {clock}"), secs)
    }
}

/// "Last run: Today 23:00 · Ran" (or that it hasn't run)
fn last_run(cx: &Ctx, id: &str) -> String {
    let r = &feed(cx)["runs"][id];
    match r["at"].as_i64() {
        Some(at) => format!("{} · {}", when_text(cx, at), r["text"].as_str().unwrap_or("")),
        None => "Hasn't run yet".into(),
    }
}

pub fn page(cx: &mut Ctx, p: &mut Page) {
    if cx.local_s("au.view") == "edit" && draft(cx).is_object() {
        return editor(cx, p);
    }
    let book = auto::load();
    let on = cx.b("automations.enabled");
    let h24 = cx.clock24();
    p.group("")
        .footer("An automation does something on its own when its trigger happens: a display connects, you join a network, it's 11 pm. Manual ones run from Search or their hotkey.")
        .row(Row::new("Automations").detail("Run your automations when their triggers happen").switch(on, cx.toggle("automations.enabled")));

    if feed(cx)["paused"].as_bool() == Some(true) {
        p.group("").row(Row::new("Paused for a few minutes").detail("Your automations ran too many times in a minute, so they wait. Check rules that set each other off.").icon("warning"));
    }
    if !book.errors.is_empty() {
        let g = p.group("Left out");
        for e in &book.errors {
            g.row(Row::text(e.clone()));
        }
    }

    // Commands waiting for you (the first time each one runs)
    let pending: Vec<(String, String)> = feed(cx)["pending"].as_array().map(|a| a.iter().map(|x| (x["id"].as_str().unwrap_or("").to_string(), x["command"].as_str().unwrap_or("").to_string())).collect()).unwrap_or_default();
    if !pending.is_empty() {
        let mut rows = Vec::new();
        for (id, command) in pending {
            let name = book.rules.iter().find(|r| r.id == id).map(|r| r.name.clone()).unwrap_or_default();
            let (i2, c2) = (id.clone(), command.clone());
            let act = cx.on(move |cx, a| {
                let (id, command) = (i2.clone(), c2.clone());
                if a.i == 0 {
                    change(cx, |b| {
                        if !b.approved.contains(&command) {
                            b.approved.push(command.clone());
                        }
                    });
                    crate::shell::ask("automations.run", json!([id]));
                } else {
                    change(cx, |b| b.rules.iter_mut().filter(|r| r.id == id).for_each(|r| r.enabled = false));
                }
            });
            rows.push(Row::new(format!("“{name}” wants to run a command")).detail(command).buttons(vec![Opt::new("Allow and run").primary(), Opt::new("Turn it off")], act));
        }
        let g = p.group("Waiting for you");
        g.footer("A command runs with your permissions. Allow it only if you wrote it or trust it.");
        for r in rows {
            g.row(r);
        }
    }

    // The rules
    let new = cx.on(|cx, _| open_editor(cx, json!({"id": "", "name": "", "enabled": true, "trigger": auto::default_trigger("display"), "conditions": [], "actions": []})));
    let mut rows = Vec::new();
    for r in &book.rules {
        let (id, en) = (r.id.clone(), r.enabled);
        let toggle = cx.on(move |cx, _| {
            let id = id.clone();
            change(cx, |b| b.rules.iter_mut().filter(|x| x.id == id).for_each(|x| x.enabled = !en));
        });
        let rule = auto::rule_value(r);
        let (id, name) = (r.id.clone(), r.name.clone());
        let acts = cx.on(move |cx, a| match a.i {
            0 => {
                crate::shell::ask("automations.run", json!([id.clone()]));
                cx.toast(format!("Running “{name}”"), None);
            }
            1 => open_editor(cx, rule.clone()),
            _ => {
                if cx.confirmed(&format!("au.remove.{id}"), format!("Press Remove again to delete “{name}”")) {
                    let id = id.clone();
                    change(cx, |b| b.rules.retain(|x| x.id != id));
                }
            }
        });
        rows.push(Row::new(r.name.clone()).detail(auto::describe(r, h24)).switch(r.enabled, toggle));
        rows.push(Row::new(last_run(cx, &r.id)).buttons(vec![Opt::new("Run now"), Opt::new("Edit"), Opt::new("Remove").danger()], acts).faded(!r.enabled || !on));
    }
    let g = p.group("Your automations");
    if rows.is_empty() {
        g.row(Row::text("No automations yet. Make one, or start from a template below."));
    }
    for r in rows {
        g.row(r);
    }
    g.row(Row::new("New automation").detail("Pick a trigger, then what to do").button("New…", new).primary());

    // Templates
    let mut rows = Vec::new();
    for (i, (title, v)) in auto::templates().into_iter().enumerate() {
        let sentence = auto::rule_from(&json!({"id": "t", "name": "t", "trigger": v["trigger"], "conditions": v["conditions"], "actions": v["actions"]})).map(|r| auto::describe(&r, h24)).unwrap_or_default();
        let add = cx.on(move |cx, _| {
            let book = auto::load();
            if let Some(r) = auto::from_template(i, &book.rules) {
                open_editor(cx, auto::rule_value(&r));
            }
        });
        rows.push(Row::new(title).detail(sentence).button("Use", add));
    }
    let g = p.group("Templates");
    g.footer("A template opens in the editor: change it, then save.");
    for r in rows {
        g.row(r);
    }

    if p.more(cx) {
        let cmds = cx.b("automations.allowCommands");
        p.group("Advanced")
            .footer("Off by default. A rule's command runs only after you allow that exact command once. Tessera commands (the allow-list) never need this.")
            .row(Row::new("Allow shell commands").detail("Lets an automation run a command of your own").switch(cmds, cx.toggle("automations.allowCommands")));
    }
    p.end_more();
}

// ── The builder ────────────────────────────────────────────────────────────

const WEEK: [&str; 7] = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];

/// A text field of the draft: `at` is where in it (the trigger, the n-th
/// condition or action) and `key` the field
fn field_row(cx: &mut Ctx, label: &str, detail: &str, value: &str, placeholder: &str, at: Spot, key: &'static str) -> Row {
    // (as it's typed, `i` 0, too: Save clicked straight after typing doesn't
    // take the field's focus, and the text was lost; 24 Dec)
    let id = cx.on(move |cx, a| set_at(cx, at, key, json!(if a.i == 1 { a.s.trim() } else { a.s.as_str() })));
    Row::new(label).detail(detail).field(value, placeholder, id)
}

/// Which part of the draft a control changes
#[derive(Clone, Copy)]
enum Spot {
    Trigger,
    Condition(usize),
    Action(usize),
}

impl Spot {
    /// (None when it isn't there: a list that changed since the page was built)
    fn get<'a>(&self, d: &'a mut Value) -> Option<&'a mut Value> {
        let part = match self {
            Spot::Trigger => d.get_mut("trigger"),
            Spot::Condition(i) => d.get_mut("conditions").and_then(|l| l.get_mut(*i)),
            Spot::Action(i) => d.get_mut("actions").and_then(|l| l.get_mut(*i)),
        };
        part.filter(|p| p.is_object())
    }
}

/// Every text of the draft without the spaces round it (they're kept as
/// they're typed until Save)
fn trim_text(v: &mut Value) {
    match v {
        Value::String(s) => *s = s.trim().to_string(),
        Value::Array(l) => l.iter_mut().for_each(trim_text),
        Value::Object(o) => o.values_mut().for_each(trim_text),
        _ => {}
    }
}

/// Set one key of a part of the draft
fn set_at(cx: &mut Ctx, at: Spot, key: &str, v: Value) {
    edit(cx, |d| {
        if let Some(part) = at.get(d) {
            part[key] = v;
        }
    });
}

fn seg(cx: &mut Ctx, label: &str, options: &[&str], values: Vec<Value>, current: &Value, at: Spot, key: &'static str) -> Row {
    let index = values.iter().position(|v| v == current).unwrap_or(0) as i32;
    let id = cx.on(move |cx, a| {
        if let Some(v) = values.get(a.i.max(0) as usize) {
            set_at(cx, at, key, v.clone());
        }
    });
    Row::new(label).segmented(options, index, id).width(if options.len() > 2 { 300.0 } else { 220.0 })
}

fn percent_row(cx: &mut Ctx, label: &str, v: &Value, at: Spot) -> Row {
    let n = v["percent"].as_f64().unwrap_or(50.0) as f32;
    let id = cx.on(move |cx, a| set_at(cx, at, "percent", json!((a.f / 5.0).round() as i64 * 5)));
    Row::new(label).detail(format!("{}%", n.round())).slider(n, 0.0, 100.0, 5.0, id)
}

fn space_row(cx: &mut Ctx, v: &Value, at: Spot, any: bool) -> Row {
    let mut opts: Vec<String> = if any { vec!["Where it opens".to_string()] } else { vec![] };
    opts.extend((1..=9).map(|n| format!("Space {n}")));
    let n = v["space"].as_i64().unwrap_or(if any { 0 } else { 1 });
    let index = (if any { n } else { n - 1 }).max(0) as i32;
    let id = cx.on(move |cx, a| set_at(cx, at, "space", json!(if any { a.i.max(0) } else { a.i.max(0) + 1 })));
    Row::new("On space").choice(&opts, index, id)
}

/// The names you'd type for what's around now (a hint under a field)
fn around(cx: &Ctx, kind: &str) -> String {
    let shell = cx.shell;
    let list: Vec<String> = match kind {
        "display" => shell.get::<crate::services::clients::Windows>().map(|w| w.monitors.iter().map(|m| if m.description.is_empty() { m.name.clone() } else { format!("{} ({})", m.description, m.name) }).collect()).unwrap_or_default(),
        "bluetooth" => shell.get::<crate::services::bluez::Bluetooth>().map(|b| b.devices.iter().filter(|d| d.paired).map(|d| d.name.clone()).collect()).unwrap_or_default(),
        "wifi" => shell.get::<crate::services::status::Wifi>().map(|w| w.ssid.clone()).filter(|s| !s.is_empty()).into_iter().collect(),
        _ => vec![],
    };
    if list.is_empty() {
        String::new()
    } else {
        format!("Now: {}", list.join(", "))
    }
}

fn trigger_rows(cx: &mut Ctx, t: &Value) -> Vec<Row> {
    let kinds: Vec<String> = auto::TRIGGER_KINDS.iter().map(|(_, l)| l.to_string()).collect();
    let kind = t["kind"].as_str().unwrap_or("").to_string();
    let index = auto::TRIGGER_KINDS.iter().position(|(k, _)| *k == kind).unwrap_or(0) as i32;
    let pick = cx.on(|cx, a| {
        if let Some((k, _)) = auto::TRIGGER_KINDS.get(a.i.max(0) as usize) {
            edit(cx, |d| d["trigger"] = auto::default_trigger(k));
        }
    });
    let mut rows = vec![Row::new("When").choice(&kinds, index, pick).menu_choice()];
    let at = Spot::Trigger;
    let s = |k: &str| t[k].as_str().unwrap_or("").to_string();
    match kind.as_str() {
        "time" => {
            rows.push(field_row(cx, "At", "A time like 23:00", &s("at"), "09:00", at, "at"));
            let days: Vec<u64> = t["days"].as_array().map(|a| a.iter().filter_map(Value::as_u64).collect()).unwrap_or_default();
            let chips: Vec<Opt> = WEEK.iter().enumerate().map(|(i, d)| Opt::new(*d).on(days.is_empty() || days.contains(&(i as u64)))).collect();
            let id = cx.on(move |cx, a| {
                let i = a.i.max(0) as u64;
                edit(cx, |d| {
                    let mut cur: Vec<u64> = d["trigger"]["days"].as_array().map(|a| a.iter().filter_map(Value::as_u64).collect()).unwrap_or_default();
                    if cur.is_empty() {
                        cur = (0..7).collect();
                    }
                    if cur.contains(&i) {
                        cur.retain(|x| *x != i);
                    } else {
                        cur.push(i);
                    }
                    cur.sort_unstable();
                    // (all seven, or none at all: every day)
                    if cur.len() == 7 || cur.is_empty() {
                        cur.clear();
                    }
                    d["trigger"]["days"] = json!(cur);
                });
            });
            rows.push(Row::new("On").detail("All lit: every day").chips(chips, id).width(320.0).wrap(cx.material));
        }
        "display" => {
            rows.push(seg(cx, "The display", &["Connects", "Disconnects"], vec![json!("connected"), json!("disconnected")], &t["event"], at, "event"));
            let hint = around(cx, "display");
            rows.push(field_row(cx, "Which display", &if hint.is_empty() { "Part of its name, or empty for any".into() } else { hint }, &s("match"), "Any display", at, "match"));
        }
        "wifi" => {
            rows.push(seg(cx, "I", &["Join", "Leave"], vec![json!("joined"), json!("left")], &t["event"], at, "event"));
            let hint = around(cx, "wifi");
            rows.push(field_row(cx, "Network", &if hint.is_empty() { "Its name exactly, or empty for any".into() } else { hint }, &s("ssid"), "Any network", at, "ssid"));
        }
        "power" => rows.push(seg(cx, "The charger is", &["Plugged in", "Unplugged"], vec![json!("plugged"), json!("unplugged")], &t["event"], at, "event")),
        "battery" => {
            let n = t["below"].as_f64().unwrap_or(20.0) as f32;
            let id = cx.on(|cx, a| set_at(cx, Spot::Trigger, "below", json!(((a.f / 5.0).round() as i64 * 5).clamp(5, 95))));
            rows.push(Row::new("Below").detail(format!("{}%", n.round())).slider(n, 5.0, 95.0, 5.0, id));
        }
        "bluetooth" => {
            let hint = around(cx, "bluetooth");
            rows.push(field_row(cx, "Device", &if hint.is_empty() { "Its name, or empty for any headphones".into() } else { format!("Paired: {}", hint.trim_start_matches("Now: ")) }, &s("device"), "Any headphones", at, "device"));
        }
        "app" => {
            rows.push(seg(cx, "The app", &["Opens", "Closes"], vec![json!("opened"), json!("closed")], &t["event"], at, "event"));
            rows.push(field_row(cx, "App", "Its name, like Code or Firefox", &s("app"), "App name", at, "app"));
        }
        "manual" => {
            rows.push(field_row(cx, "In Search as", "Words that find it in Search; its name works too", &s("phrase"), "Optional", at, "phrase"));
            rows.push(field_row(cx, "Hotkey", "Like SUPER + ALT + W; empty for none", &s("keys"), "None", at, "keys"));
        }
        _ => {}
    }
    rows
}

fn condition_rows(cx: &mut Ctx, i: usize, c: &Value) -> Vec<Row> {
    let at = Spot::Condition(i);
    let kind = c["kind"].as_str().unwrap_or("");
    let label = auto::CONDITION_KINDS.iter().find(|(k, _)| *k == kind).map_or("Condition", |x| x.1);
    let remove = cx.on(move |cx, _| edit(cx, |d| {
        if let Some(a) = d["conditions"].as_array_mut() {
            if i < a.len() {
                a.remove(i);
            }
        }
    }));
    let mut rows = vec![Row::new(label).button("Remove", remove).minor()];
    let s = |k: &str| c[k].as_str().unwrap_or("").to_string();
    match kind {
        "time" => {
            rows.push(field_row(cx, "From", "", &s("from"), "09:00", at, "from"));
            rows.push(field_row(cx, "To", "Past midnight is fine: 22:00 to 07:00", &s("to"), "17:00", at, "to"));
        }
        "battery" => rows.push(seg(cx, "Only when", &["On battery", "Plugged in"], vec![json!(true), json!(false)], &c["on"], at, "on")),
        "displays" => {
            rows.push(seg(cx, "Displays", &["At least", "Exactly", "At most"], vec![json!("atLeast"), json!("exactly"), json!("atMost")], &c["op"], at, "op"));
            rows.push(seg(cx, "How many", &["1", "2", "3", "4"], (1..=4).map(|n| json!(n)).collect(), &c["n"], at, "n"));
        }
        "focus" => rows.push(seg(cx, "Only when", &["Focus is on", "Focus is off"], vec![json!(true), json!(false)], &c["on"], at, "on")),
        _ => {}
    }
    rows
}

/// The Focus modes as Settings → Focus has them (the shell's feed), else the four every install starts with
fn focus_modes(cx: &Ctx) -> Vec<(String, String)> {
    let list: Vec<(String, String)> = cx.feed["notify"]["focus"]["modes"]
        .as_array()
        .map(|a| a.iter().filter_map(|m| Some((m["id"].as_str()?.to_string(), m["name"].as_str().unwrap_or("").to_string()))).collect())
        .unwrap_or_default();
    if list.is_empty() {
        ["dnd", "work", "personal", "sleep"].iter().map(|id| (id.to_string(), auto::focus_name(id, ""))).collect()
    } else {
        list
    }
}

/// The modes a Focus action can pick: turning off can also be "Any mode"
pub fn mode_choices(modes: &[(String, String)], on: bool) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = if on { vec![] } else { vec![(String::new(), "Any mode".to_string())] };
    out.extend(modes.iter().map(|(id, name)| (id.clone(), if name.is_empty() { auto::focus_name(id, "") } else { name.clone() })));
    out
}

fn action_rows(cx: &mut Ctx, i: usize, a: &Value, n: usize) -> Vec<Row> {
    let at = Spot::Action(i);
    let kind = a["kind"].as_str().unwrap_or("").to_string();
    let label = auto::ACTION_KINDS.iter().find(|(k, _)| *k == kind).map_or("Action", |x| x.1);
    let tools = cx.on(move |cx, x| edit(cx, |d| {
        let Some(list) = d["actions"].as_array_mut() else { return };
        match x.i {
            0 if i > 0 && i < list.len() => list.swap(i, i - 1),
            1 if i + 1 < list.len() => list.swap(i, i + 1),
            2 if i < list.len() => {
                list.remove(i);
            }
            _ => {}
        }
    }));
    let mut rows = vec![Row::new(format!("{}. {label}", i + 1)).buttons(vec![Opt::new("").icon("arrow-up").off(i == 0), Opt::new("").icon("arrow-down").off(i + 1 >= n), Opt::new("Remove")], tools)];
    let s = |k: &str| a[k].as_str().unwrap_or("").to_string();
    match kind.as_str() {
        "open" => {
            rows.push(field_row(cx, "App", "Its name, like Code or Firefox", &s("app"), "App name", at, "app"));
            rows.push(space_row(cx, a, at, true));
        }
        "move" => {
            rows.push(field_row(cx, "App", "Its open windows move", &s("app"), "App name", at, "app"));
            rows.push(space_row(cx, a, at, false));
        }
        "volume" => rows.push(percent_row(cx, "Volume", a, at)),
        "brightness" => rows.push(percent_row(cx, "Brightness", a, at)),
        "focus" | "dnd" => {
            let modes = focus_modes(cx);
            let on = a["on"].as_bool().unwrap_or(true);
            let mode = s("mode");
            rows.push(seg(cx, "Turn", &["On", "Off"], vec![json!(true), json!(false)], &json!(on), at, "on"));
            // (off: "Any mode" turns off whichever is on)
            let opts = mode_choices(&modes, on);
            let names: Vec<String> = opts.iter().map(|(_, n)| n.clone()).collect();
            let index = opts.iter().position(|(id, _)| *id == mode).unwrap_or(0) as i32;
            let id = cx.on(move |cx, x| {
                if let Some((id, name)) = opts.get(x.i.max(0) as usize).cloned() {
                    edit(cx, |d| {
                        let Some(p) = at.get(d) else { return };
                        p["kind"] = json!("focus");
                        p["mode"] = json!(id);
                        p["name"] = json!(if id.is_empty() { String::new() } else { name });
                    });
                }
            });
            rows.push(Row::new("Mode").choice(&names, index, id).menu_choice());
        }
        "wifi" => rows.push(seg(cx, "Wi-Fi", &["On", "Off"], vec![json!(true), json!(false)], &a["on"], at, "on")),
        "bluetooth" => rows.push(seg(cx, "Bluetooth", &["On", "Off"], vec![json!(true), json!(false)], &a["on"], at, "on")),
        "look" => rows.push(seg(cx, "Look", &["Glass", "Material"], vec![json!("glass"), json!("material")], &a["look"], at, "look")),
        "appearance" => rows.push(seg(cx, "Appearance", &["Light", "Dark", "Auto"], vec![json!("light"), json!("dark"), json!("auto")], &a["mode"], at, "mode")),
        "power" => rows.push(seg(cx, "Power mode", &["Low Power", "Balanced", "Performance"], auto::POWER_MODES.iter().map(|m| json!(m)).collect(), &a["mode"], at, "mode")),
        "wallpaper" => {
            let id = cx.on(move |cx, x| {
                if x.i == 2 {
                    cx.choose_file(&x.id, false, "Choose a picture", "~/Pictures", "Images|*.jpg *.jpeg *.png *.webp");
                } else {
                    // (as it's typed, too: field_row)
                    set_at(cx, at, "path", json!(if x.i == 1 { x.s.trim() } else { x.s.as_str() }));
                }
            });
            rows.push(Row::new("Picture").path(s("path"), "A picture file", id));
        }
        "url" => rows.push(field_row(cx, "Link", "Opens in the quick-look browser", &s("url"), "https://", at, "url")),
        "notify" => {
            rows.push(field_row(cx, "Title", "", &s("title"), "Title", at, "title"));
            rows.push(field_row(cx, "Text", "", &s("body"), "Optional", at, "body"));
        }
        "ipc" => {
            let line: String = std::iter::once(s("target")).chain(std::iter::once(s("func"))).chain(a["args"].as_array().into_iter().flatten().filter_map(|x| x.as_str().map(String::from))).collect::<Vec<_>>().join(" ");
            // (as typed until it's left: the words alone lose the space
            // before the next one)
            let line = a["typed"].as_str().map_or(line, String::from);
            let id = cx.on(move |cx, x| {
                if x.i < 2 {
                    let words: Vec<String> = x.s.split_whitespace().map(String::from).collect();
                    let typed = if x.i == 1 { Value::Null } else { json!(x.s) };
                    edit(cx, |d| {
                        let Some(p) = at.get(d) else { return };
                        p["target"] = json!(words.first().cloned().unwrap_or_default());
                        p["func"] = json!(words.get(1).cloned().unwrap_or_default());
                        p["args"] = json!(words.iter().skip(2).cloned().collect::<Vec<_>>());
                        p["typed"] = typed;
                    });
                }
            });
            let allowed: Vec<&str> = auto::IPC_ALLOW.iter().map(|(t, _)| *t).collect();
            rows.push(Row::new("Command").detail(format!("Only these: {} (like “panels toggle controlCenter” or “shortcut darkMode”)", allowed.join(", "))).field(if a["typed"].is_string() { line.as_str() } else { line.trim() }, "panels toggle controlCenter", id).width(260.0));
        }
        "command" => {
            rows.push(field_row(cx, "Shell command", "Advanced. Runs with your permissions, only after you allow it once.", &s("command"), "Command", at, "command"));
        }
        _ => {}
    }
    rows
}

fn editor(cx: &mut Ctx, p: &mut Page) {
    let d = draft(cx);
    let is_new = d["id"].as_str().unwrap_or("").is_empty();
    let h24 = cx.clock24();

    // Cancel / Save
    let head = cx.on(|cx, a| {
        if a.i == 0 {
            cx.local_set("au.view", "list");
            return;
        }
        let mut d = draft(cx);
        trim_text(&mut d);
        let mut book = auto::load();
        if book.broken {
            book = Book::default();
        }
        if d["id"].as_str().unwrap_or("").is_empty() {
            d["id"] = json!(auto::new_id(&book.rules));
        }
        if d["name"].as_str().unwrap_or("").trim().is_empty() {
            let t = auto::trigger_from(&d["trigger"]).map(|t| auto::trigger_text(&t, true)).unwrap_or_default();
            d["name"] = json!(if t.is_empty() { "My automation".to_string() } else { t });
        }
        match auto::rule_from(&d) {
            Err(why) => cx.local_set("au.error", format!("Can't save yet: {why}.")),
            Ok(rule) => {
                if matches!(rule.actions.iter().find(|a| matches!(a, auto::Action::Command { .. })), Some(_)) && !cx.b("automations.allowCommands") {
                    cx.local_set("au.error", "Shell commands are off. Turn on Allow shell commands (More options), or remove the command.");
                    return;
                }
                match book.rules.iter().position(|r| r.id == rule.id) {
                    Some(i) => book.rules[i] = rule,
                    None if book.rules.len() >= auto::MAX_RULES => {
                        cx.local_set("au.error", format!("You have {} automations, the most there can be. Remove one first.", auto::MAX_RULES));
                        return;
                    }
                    None => book.rules.push(rule),
                }
                store(cx, &book);
                cx.local_set("au.view", "list");
                cx.local.remove("au.draft");
            }
        }
    });
    let title = if is_new { "New automation".to_string() } else { d["name"].as_str().unwrap_or("").to_string() };
    let sentence = auto::rule_from(&json!({"id": "x", "name": "x", "trigger": d["trigger"], "conditions": d["conditions"], "actions": d["actions"]})).map(|r| auto::describe(&r, h24));
    let g = p.group("");
    g.row(Row::new(title).detail(match &sentence {
        Ok(s) => s.clone(),
        Err(_) if d["actions"].as_array().map_or(true, Vec::is_empty) => "Add something to do".into(),
        Err(why) => format!("Not finished: {why}"),
    }).buttons(vec![Opt::new("Cancel"), Opt::new("Save").primary()], head));
    let err = cx.local_s("au.error");
    if !err.is_empty() {
        g.row(Row::text(err).tone(2));
    }
    let name = cx.on(|cx, a| {
        let s = if a.i == 1 { a.s.trim() } else { a.s.as_str() };
        edit(cx, |d| d["name"] = json!(s));
    });
    let en = d["enabled"].as_bool().unwrap_or(true);
    let toggle = cx.on(move |cx, _| edit(cx, |d| d["enabled"] = json!(!en)));
    g.row(Row::new("Name").field(d["name"].as_str().unwrap_or(""), "Like Work layout", name));
    g.row(Row::new("On").detail("Off: it never runs on its own").switch(en, toggle));

    // When
    let rows = trigger_rows(cx, &d["trigger"]);
    let g = p.group("When");
    for r in rows {
        g.row(r);
    }

    // Only if
    let conds: Vec<Value> = d["conditions"].as_array().cloned().unwrap_or_default();
    let mut rows = Vec::new();
    for (i, c) in conds.iter().enumerate() {
        rows.extend(condition_rows(cx, i, c));
    }
    let add = cx.on(|cx, a| {
        if let Some((k, _)) = auto::CONDITION_KINDS.get(a.i.max(0) as usize) {
            edit(cx, |d| {
                if !d["conditions"].is_array() {
                    d["conditions"] = json!([]);
                }
                if d["conditions"].as_array().is_some_and(|l| l.len() < auto::MAX_CONDITIONS) {
                    d["conditions"].as_array_mut().unwrap().push(auto::default_condition(k));
                }
            });
        }
    });
    let g = p.group("Only if");
    g.footer("Optional: every condition must hold for it to run.");
    for r in rows {
        g.row(r);
    }
    g.row(Row::new("Add a condition").buttons(auto::CONDITION_KINDS.iter().map(|(_, l)| Opt::new(*l)).collect(), add));

    // Do
    let acts: Vec<Value> = d["actions"].as_array().cloned().unwrap_or_default();
    let mut rows = Vec::new();
    for (i, a) in acts.iter().enumerate() {
        rows.extend(action_rows(cx, i, a, acts.len()));
    }
    let commands = cx.b("automations.allowCommands");
    let kinds: Vec<(&str, &str)> = auto::ACTION_KINDS.iter().copied().filter(|(k, _)| *k != "command" || commands).collect();
    let mut labels = vec!["Add an action…".to_string()];
    labels.extend(kinds.iter().map(|(_, l)| l.to_string()));
    let ks: Vec<String> = kinds.iter().map(|(k, _)| k.to_string()).collect();
    let add = cx.on(move |cx, a| {
        if a.i < 1 {
            return;
        }
        let Some(k) = ks.get(a.i as usize - 1).cloned() else { return };
        edit(cx, |d| {
            if !d["actions"].is_array() {
                d["actions"] = json!([]);
            }
            if d["actions"].as_array().is_some_and(|l| l.len() < auto::MAX_ACTIONS) {
                d["actions"].as_array_mut().unwrap().push(auto::default_action(&k));
            }
        });
    });
    let g = p.group("Do");
    g.footer("In this order. Switching the look restarts the shell, so it always goes last.");
    for r in rows {
        g.row(r);
    }
    g.row(Row::new("Add").choice(&labels, 0, add).menu_choice());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn focus_actions_pick_a_mode_and_off_can_be_any() {
        let modes = vec![("dnd".to_string(), "Do Not Disturb".to_string()), ("reading-1".to_string(), "Reading".to_string()), ("work".to_string(), String::new())];
        let on = mode_choices(&modes, true);
        assert_eq!(on.iter().map(|x| x.1.as_str()).collect::<Vec<_>>(), vec!["Do Not Disturb", "Reading", "Work"]);
        let off = mode_choices(&modes, false);
        assert_eq!(off[0], (String::new(), "Any mode".to_string()));
        assert_eq!(off.len(), 4);
    }

    #[test]
    fn a_spot_is_its_part_of_the_draft() {
        let mut d = json!({"trigger": {"kind": "wifi", "ssid": ""}, "conditions": [{"kind": "time"}], "actions": [{"kind": "open", "app": ""}]});
        Spot::Trigger.get(&mut d).unwrap()["ssid"] = json!("Home");
        Spot::Action(0).get(&mut d).unwrap()["app"] = json!("code");
        Spot::Condition(0).get(&mut d).unwrap()["from"] = json!("09:00");
        // (gone since the page was built: nothing, never a panic)
        assert!(Spot::Action(3).get(&mut d).is_none());
        assert!(Spot::Condition(1).get(&mut d).is_none());
        assert_eq!(d["trigger"]["ssid"], "Home");
        assert_eq!(d["actions"][0], json!({"kind": "open", "app": "code"}));
        assert_eq!(d["conditions"][0]["from"], "09:00");
    }
}
