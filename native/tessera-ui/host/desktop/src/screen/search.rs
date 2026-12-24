//! Spotlight's shell-side half (shell/services/Search.qml's "Search drawn in
//! Rust" part, rustQuery / rustSend / rustRun / rustAction / rustCommand).
//! The Rust spotlight ranks apps, actions, answers, conversions, definitions,
//! files and the web itself (surfaces/spotlight/src/rank.rs, providers.rs);
//! what it asks the host for is the rows only the shell knows:
//!   `search.query [raw, store]` → `{"to":"spotlight","extras":{q, ai, cast,
//!       intents, reminder, store, calendar, contacts, notes, shots, clipboard}}`
//!   `search.run [key]` runs a row of those; `search.action [title]` an
//!       action by its title; `search.command [cmd]` a ">command".
//! Differences (their owners are other hosts): no intents (Intents is the
//! shell host's), no reminder row (Calendar.parseQuick), no App Store rows
//! (sharing host), no contacts (CloudAccounts); cast actions are empty.

use super::{clipboard, files, livetext, util};
use serde_json::{json, Value};
use std::collections::HashMap;
use tessera_core::host::{Host, Service};
use tessera_core::services::clipboard as cb;

/// What a row does when picked
#[derive(Clone, Debug)]
enum Run {
    Paste { id: Option<String>, image: Option<String>, text: String },
    NotificationCenter,
    OpenFile(String),
    /// (path, what was searched for: LiveText.preview(path, query))
    PreviewShot(String, String),
    /// Panels.openAppStore(app): the store, on that app (null: the store)
    AppStore(Value),
    /// a recently closed window, by its id (host-desktop wm/reopen.rs)
    Reopen(u64),
    /// a manual automation, by its rule id (host-shell's automations.run)
    Automation(String),
}

/// The recently closed windows Search shows for a query (the shell state's
/// `recentlyClosed`, most recent first): all of them for "recently
/// closed" or "reopen" (or their start), else those whose app or title has
/// what was typed (at most 3)
pub fn closed_matches(list: &Value, q: &str) -> Vec<Value> {
    let q = q.trim().to_lowercase();
    let n = q.chars().count();
    let all = n >= 3 && (["recently closed", "reopen", "reopen closed window"].iter().any(|w| w.starts_with(q.as_str()) || q.starts_with(w)) || (n >= 4 && "closed windows".starts_with(q.as_str())));
    let rows = list.as_array().cloned().unwrap_or_default();
    if all {
        return rows.into_iter().take(10).collect();
    }
    if n < 3 {
        return Vec::new();
    }
    rows.into_iter().filter(|c| ["name", "title"].iter().any(|k| c[*k].as_str().is_some_and(|s| s.to_lowercase().contains(&q)))).take(3).collect()
}

/// "2026-10-27 1432 Call the bank" → "Call the bank", and the quick note's
/// own names, "2026-10-27 093015123-ab12cd34 Call the bank" (notes.rs: the
/// date, the time to the millisecond, a short random tag)
pub fn note_title(name: &str) -> String {
    let b = name.as_bytes();
    let date = b.len() > 11 && b[..4].iter().all(u8::is_ascii_digit) && b[4] == b'-' && b[5..7].iter().all(u8::is_ascii_digit) && b[7] == b'-' && b[8..10].iter().all(u8::is_ascii_digit) && b[10] == b' ';
    if !date {
        return name.to_string();
    }
    // (all ASCII up to the space after the stamp: slicing there is safe)
    let rest = &name[11..];
    let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
    if digits < 4 {
        return name.to_string();
    }
    let mut after = &rest[digits..];
    if let Some(t) = after.strip_prefix('-') {
        let tag = t.bytes().take_while(u8::is_ascii_alphanumeric).count();
        after = &t[tag..];
    }
    match after.strip_prefix(' ') {
        Some(title) if !title.trim().is_empty() => title.to_string(),
        _ => name.to_string(),
    }
}

/// The saved-layout actions for a query (as the cast actions are: title,
/// glyph, keywords), only while its words ask for layouts ("lay…",
/// "arra…"): "save layout Work" names the layout (as typed); each saved
/// one restores. Titles keep what follows their colon as typed (rank::shown).
pub fn layout_actions(raw: &str, names: impl FnOnce() -> Vec<String>) -> Vec<Value> {
    let q = raw.trim().to_lowercase();
    let words: Vec<&str> = q.split_whitespace().collect();
    let asks = words.iter().any(|w| (w.len() >= 3 && "layouts".starts_with(w)) || w.starts_with("layout") || (w.len() >= 4 && "arrange".starts_with(w)));
    if !asks {
        return Vec::new();
    }
    let a = |title: String, keywords: String| json!({"title": title, "glyph": "layout", "keywords": keywords});
    let mut out = Vec::new();
    // ("save layout Work": the name as typed, after those two words)
    if words.len() > 2 && words[0] == "save" && words[1].starts_with("layout") {
        let name: Vec<&str> = raw.split_whitespace().skip(2).collect();
        out.push(a(format!("Save Layout As: {}", name.join(" ")), q.clone()));
    }
    out.push(a("Save Layout".into(), "save layout space windows arrangement".into()));
    out.push(a("Arrange Windows by App".into(), "arrange layout by app side by side tile".into()));
    for n in names().into_iter().take(8) {
        out.push(a(format!("Restore Layout: {n}"), format!("restore layout {}", n.to_lowercase())));
    }
    out
}

/// The usual setups for a query (`offer`: wm/setups.rs' list, its names):
/// while its words ask for one ("setup", "usual", "workspace", "layout",
/// "arrange"), or begin the name of an app of one (4 letters or more)
pub fn setup_actions(raw: &str, offer: &Value) -> Vec<Value> {
    let q = raw.trim().to_lowercase();
    let asks = q.split_whitespace().any(|w| w.len() >= 4 && ["setups", "usual", "workspaces", "layouts", "arrange"].iter().any(|k| k.starts_with(w)));
    let names = |n: &str| q.len() >= 4 && n.to_lowercase().replace(" and ", ", ").split(", ").any(|a| a.starts_with(&q));
    offer
        .as_array()
        .map(|l| l.iter().filter_map(|s| s["name"].as_str()).filter(|n| asks || names(n)).map(|n| json!({"title": format!("Open Usual Setup: {n}"), "glyph": "layout", "keywords": format!("open usual setup workspace layout arrange {}", n.to_lowercase())})).collect())
        .unwrap_or_default()
}

/// A manual automation's line in Search: "Shortcut · turn Do Not Disturb on…"
pub fn automation_line(r: &tessera_core::automations::Rule, h24: bool) -> String {
    let d = tessera_core::automations::describe(r, h24);
    let what = d.split_once(", ").map_or(d.as_str(), |x| x.1);
    format!("Shortcut · {what}")
}

#[derive(Default)]
pub struct SearchSvc {
    runs: HashMap<String, Run>,
    index: Option<(std::time::SystemTime, Value)>,
    /// what Spotlight asked the store about (Search.qml's rustAsked[1]), and
    /// the store's answer last sent: a newer one (host-sharing's appstore.quick)
    /// answers the query again
    store_q: String,
    /// the automations file, read again only when it changed
    automations: Option<(Option<std::time::SystemTime>, Vec<tessera_core::automations::Rule>)>,
    store_rev: i64,
    /// the notes folder's notes (modified, name, path), listed at most every
    /// few seconds: not on every keystroke in Spotlight
    notes: Option<(std::time::Instant, String, Vec<(i64, String, String)>)>,
}

/// How long the listed notes are used before the folder is read again
const NOTES_FRESH: std::time::Duration = std::time::Duration::from_secs(5);

/// The notes in a folder: (modified, name, path) of each .md, .markdown and .txt
fn list_notes(folder: &str) -> Vec<(i64, String, String)> {
    std::fs::read_dir(folder)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let p = e.path();
            let ext = p.extension()?.to_str()?.to_lowercase();
            if !["md", "markdown", "txt"].contains(&ext.as_str()) || !e.file_type().ok()?.is_file() {
                return None;
            }
            let name = p.file_stem()?.to_string_lossy().into_owned();
            let m = e.metadata().ok()?.modified().ok()?.duration_since(std::time::UNIX_EPOCH).ok()?.as_secs() as i64;
            Some((m, name, p.to_string_lossy().into_owned()))
        })
        .collect()
}

impl SearchSvc {
    pub fn new() -> Self {
        Self::default()
    }

    /// The automations' rules, re-read only when the file changed
    fn automations(&mut self) -> &[tessera_core::automations::Rule] {
        let p = tessera_core::automations::path();
        let m = std::fs::metadata(&p).and_then(|m| m.modified()).ok();
        if self.automations.as_ref().map_or(true, |(t, _)| *t != m) {
            self.automations = Some((m, tessera_core::automations::load_from(&p).rules));
        }
        &self.automations.as_ref().unwrap().1
    }

    /// The screenshot index, re-read only when its file changed
    fn shots(&mut self) -> &Value {
        let m = std::fs::metadata(livetext::index_file()).and_then(|m| m.modified()).ok();
        let stale = match (&self.index, m) {
            (Some((t, _)), Some(m)) => *t != m,
            (None, _) => true,
            (_, None) => true,
        };
        if stale {
            self.index = Some((m.unwrap_or(std::time::UNIX_EPOCH), livetext::read_index()));
        }
        &self.index.as_ref().unwrap().1
    }

    fn pack(&mut self, list: Vec<(Value, Run)>, n: &mut usize) -> Vec<Value> {
        list.into_iter()
            .map(|(mut row, run)| {
                let key = format!("r{n}");
                *n += 1;
                self.runs.insert(key.clone(), run);
                row["key"] = json!(key);
                row
            })
            .collect()
    }

    fn row(section: &str, title: &str, subtitle: &str, glyph: &str) -> Value {
        json!({"section": section, "title": title, "subtitle": subtitle, "glyph": glyph, "icon": "", "picture": "", "path": "", "loading": false})
    }

    fn ai_meta(h: &Host) -> Value {
        // (the one registry: a local model first, by name)
        let (configured, name) = tessera_core::services::ai::registry::shown(h.cfg(), tessera_core::util::on_path("ollama"));
        json!({"configured": configured, "name": name})
    }

    fn query(&mut self, h: &mut Host, raw: &str) {
        let q = raw.trim().to_lowercase();
        let raw = raw.trim();
        self.runs.clear();
        let mut n = 0usize;
        let mut out = json!({"q": raw, "ai": Self::ai_meta(h), "cast": [], "intents": [], "reminder": [], "store": [], "calendar": [], "contacts": [], "notes": [], "shots": [], "clipboard": [], "closed": []});
        // Saved window layouts (wm/layouts.rs), as actions while the words ask for them
        let mut acts = setup_actions(raw, h.state("setups.offer"));
        acts.extend(layout_actions(raw, tessera_core::wm::layouts::names));
        if let Some(c) = out["cast"].as_array_mut() {
            c.extend(acts);
        }
        if let Some(rest) = raw.strip_prefix(';') {
            let rows = h.st.shell.get::<cb::History>().map(|hist| cb::filtered(hist, rest, cb::Filter::All, tessera_core::util::now_ms())).unwrap_or_default();
            let list = rows
                .into_iter()
                .take(30)
                .map(|r| {
                    let is_image = r.image.is_some();
                    let title = if is_image { "Image".to_string() } else { r.text.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(120).collect() };
                    let row = Self::row(if r.pinned() { "Pinned" } else { "Clipboard" }, &title, "", if is_image { "image" } else { "clipboard-text" });
                    let run = match (&r.pin, &r.entry) {
                        (Some(p), _) => Run::Paste { id: None, image: p.image.clone(), text: p.text.clone().unwrap_or_default() },
                        (_, Some(e)) => Run::Paste { id: Some(e.id.clone()), image: e.image.as_ref().map(|i| i.to_string_lossy().into_owned()), text: e.text.clone() },
                        _ => Run::Paste { id: None, image: None, text: r.text.clone() },
                    };
                    (row, run)
                })
                .collect();
            out["clipboard"] = json!(self.pack(list, &mut n));
        } else if !raw.is_empty() && !raw.starts_with(['?', '>', ':', '/']) {
            // Shortcuts automations run by hand, by name: on top, as the plain-language rows
            if tessera_core::settings::automations_on(h.cfg()) {
                let h24 = tessera_core::locale::clock24(h.cfg());
                let list: Vec<(Value, Run)> = tessera_core::automations::search(self.automations(), raw)
                    .into_iter()
                    .map(|r| (Self::row("Do", &format!("Run “{}”", r.name), &automation_line(r, h24), "lightning"), Run::Automation(r.id.clone())))
                    .collect();
                let rows = self.pack(list, &mut n);
                if let Some(a) = out["intents"].as_array_mut() {
                    a.extend(rows);
                }
            }
            if q.chars().count() >= 3 {
                // Calendar.search: the next year's events whose title has it
                let now = tessera_core::util::now_ms();
                let events: Vec<_> = h
                    .st
                    .shell
                    .get::<tessera_core::services::calendar::Calendar>()
                    .map(|c| c.between(now - 86_400_000, now + 366 * 86_400_000).into_iter().filter(|e| e.title.to_lowercase().contains(&q)).take(3).collect())
                    .unwrap_or_default();
                let hm = if tessera_core::locale::clock24(&h.cfg()) { "%H:%M" } else { "%-I:%M %p" };
                let list = events
                    .into_iter()
                    .map(|e| {
                        let when = if e.all_day { "All day".to_string() } else { tessera_core::util::strftime(hm, e.start / 1000) };
                        (Self::row("Calendar", &e.title, &format!("{} · {}", tessera_core::util::strftime("%a %-d %b", e.start / 1000), when), "calendar-blank"), Run::NotificationCenter)
                    })
                    .collect();
                out["calendar"] = json!(self.pack(list, &mut n));
                // Notes by name
                let folder = h.cfg()["notes"]["folder"].as_str().filter(|s| !s.is_empty()).map(String::from).unwrap_or_else(|| format!("{}/Documents/Notes", util::home()));
                let fresh = self.notes.as_ref().is_some_and(|(at, f, _)| *f == folder && at.elapsed() < NOTES_FRESH);
                if !fresh {
                    // (a folder on a drive that hasn't answered: as last listed)
                    let list = tessera_core::away::known("notes", std::path::Path::new(&folder), |d| list_notes(&d.to_string_lossy()));
                    match list {
                        Some(l) => self.notes = Some((std::time::Instant::now(), folder.clone(), l)),
                        // (another folder's notes aren't this one's)
                        None if self.notes.as_ref().is_some_and(|(_, f, _)| *f != folder) => self.notes = None,
                        None => {}
                    }
                }
                let mut found: Vec<(i64, String, String)> = self.notes.as_ref().map(|(_, _, l)| l.iter().filter(|(_, name, _)| name.to_lowercase().contains(&q)).cloned().collect()).unwrap_or_default();
                found.sort_by(|a, b| b.0.cmp(&a.0));
                let list = found.into_iter().take(4).map(|(m, name, path)| {
                    let mut row = Self::row("Notes", &note_title(&name), &tessera_core::util::strftime("%-d %b %Y", m), "note");
                    row["path"] = json!(path); // (previewed, and not a second time among Search's files)
                    (row, Run::OpenFile(path))
                }).collect();
                out["notes"] = json!(self.pack(list, &mut n));
                // Screenshots by the words in them: the words around the match, the shot as the picture
                if h.cfg()["screenshot"]["textSearch"].as_bool().unwrap_or(true) {
                    let hits = livetext::search(self.shots(), raw, 4);
                    let list = hits
                        .into_iter()
                        .map(|s| {
                            let mut row = Self::row("Screenshots", &s.snippet, &tessera_core::util::strftime(&format!("%-d %b %Y, {hm}"), s.modified), "image");
                            row["picture"] = json!(s.path);
                            row["path"] = json!(s.path);
                            (row, Run::PreviewShot(s.path, raw.to_string()))
                        })
                        .collect();
                    out["shots"] = json!(self.pack(list, &mut n));
                }
            }
        }
        // Recently closed windows (reopened where they were)
        if !raw.is_empty() && !raw.starts_with([';', '?', '>', ':', '/']) {
            let list = closed_matches(h.state("recentlyClosed"), raw)
                .into_iter()
                .map(|c| {
                    let name = c["name"].as_str().unwrap_or("");
                    let title = c["title"].as_str().unwrap_or("");
                    let mut row = Self::row("Recently closed", name, if title == name { "" } else { title }, "arrow-counter-clockwise");
                    row["icon"] = c["icon"].clone();
                    (row, Run::Reopen(c["id"].as_u64().unwrap_or(0)))
                })
                .collect();
            out["closed"] = json!(self.pack(list, &mut n));
        }
        // The App Store's few installable matches (Search.qml's store rows, as
        // it answers Rust: asked only when Spotlight said so)
        if !self.store_q.is_empty() && self.store_q == raw {
            let quick = h.state("appstore.quick").clone();
            if quick["query"].as_str() == Some(raw) {
                let apps: Vec<Value> = quick["apps"].as_array().cloned().unwrap_or_default();
                let loading = quick["loading"].as_bool().unwrap_or(false);
                let mut list: Vec<(Value, Run)> = apps
                    .iter()
                    .map(|a| {
                        let votes = a["votes"].as_i64().filter(|v| *v > 0 && a["source"] == "aur").map(|v| format!(" · {v} votes")).unwrap_or_default();
                        let mut row = Self::row("Software", a["name"].as_str().unwrap_or(""), &format!("Get · {}{votes}", a["_source"].as_str().unwrap_or("")), "package");
                        row["icon"] = a["_icon"].clone();
                        (row, Run::AppStore(a.clone()))
                    })
                    .collect();
                if loading {
                    let mut row = Self::row("Software", if apps.is_empty() { "Looking for apps…" } else { "Looking on Flathub…" }, "", "circle-notch");
                    row["loading"] = json!(true);
                    list.push((row, Run::AppStore(Value::Null)));
                }
                out["store"] = json!(self.pack(list, &mut n));
            }
        }
        h.tell("spotlight", json!({"extras": out}));
    }

    /// AppStore.lookUp / forget, as Search.qml does for Rust's query
    fn store_ask(&mut self, h: &mut Host, raw: &str, want: bool) {
        let raw = raw.trim();
        let available = tessera_core::util::on_path("pacman") || tessera_core::util::on_path("flatpak");
        if want && available && !raw.is_empty() {
            if self.store_q != raw {
                self.store_q = raw.to_string();
                self.store_rev = -1;
                h.ask("appstore.lookUp", json!([raw]));
            }
        } else if !self.store_q.is_empty() {
            self.store_q.clear();
            h.ask("appstore.forget", json!([]));
        }
    }

    /// Search.rustAction: an action by its title
    fn action(&mut self, h: &mut Host, title: &str) {
        let dark = h.st.shell.look.dark;
        match title {
            "Lock Screen" => h.ask("system.power", json!(["lock"])),
            "Sleep…" => h.ask("panels.showSession", json!(["sleep"])),
            "Restart…" => h.ask("panels.showSession", json!(["restart"])),
            "Shut Down…" => h.ask("panels.showSession", json!(["shutdown"])),
            "Log Out…" => h.ask("panels.showSession", json!(["logout"])),
            "Send Files…" => h.ask("panels.pickShare", json!([])),
            // Like Android's Quick Share tile: visible to phones nearby for a while
            "Receive with Quick Share" => {
                util::cfg_set("sharing.quickShare", json!("10min"));
                util::island_post(h, json!({"kind": "custom", "icon": "share-network", "title": "Visible to phones for 10 minutes", "subtitle": "In their Quick Share", "color": "blue"}), 4000);
            }
            "Toggle Dark Mode" => util::cfg_set("appearance.mode", json!(if dark { "light" } else { "dark" })),
            "Quick Settings" => h.ask("panels.show", json!(["controlCenter"])),
            "Notification Center" => h.ask("panels.show", json!(["notificationCenter"])),
            // (on its own tab: the sidebar opened on whichever was last)
            "Ask AI" | "Translate" => {
                h.ask("sidebar.tab", json!([if title == "Translate" { 1 } else { 0 }]));
                h.ask("panels.show", json!(["sidebar"]));
            }
            "Ask AI About the Screen" => h.ask("screen.do", json!(["select", "ask"])),
            "System Settings" => h.ask("panels.openSettings", json!([])),
            "Take Screenshot" => h.ask("screen.do", json!(["select", "screenshot"])),
            "Copy Text from Screen" => h.ask("screen.do", json!(["select", "ocr"])),
            "Record Screen" => h.ask("screen.do", json!(["select", "record"])),
            "Keyboard Shortcuts" | "Periodic Table" => h.ask("panels.show", json!(["cheatsheet"])),
            "On-Screen Keyboard" => h.ask("panels.show", json!(["keyboard"])),
            "Clipboard History" => h.ask("panels.show", json!(["clipboard"])),
            "Overlay Widgets" => h.ask("panels.show", json!(["overlay"])),
            "Identify Song" => h.ask("system.identifySong", json!([])),
            "Run Health Check" => h.ask("show", json!(["health"])),
            "Report a Bug…" => h.ask("show", json!(["bugReport"])),
            "Check for Updates" => h.ask("system.checkUpdates", json!([])),
            "Change Wallpaper" => h.ask("panels.show", json!(["wallpaper"])),
            "Show Today" => {
                h.ask("panels.closeOpen", json!([]));
                h.ask("today.show", json!([""]));
            }
            "Screen Recording Options" => {
                h.ask("panels.closeOpen", json!([]));
                h.ask("recorder.options", json!([]));
            }
            "Stages" => {
                let on = h.cfg()["stageManager"]["enabled"].as_bool().unwrap_or(false);
                util::cfg_set("stageManager.enabled", json!(!on));
            }
            "Software" => h.ask("panels.openAppStore", json!([])),
            "App Drawer" => h.ask("panels.show", json!(["launchpad"])),
            "All Windows" => h.ask("panels.show", json!(["missionControl"])),
            // the usual setups (setup_actions)
            t if t.starts_with("Open Usual Setup: ") => {
                let name = &t["Open Usual Setup: ".len()..];
                let id = h.state("setups.offer").as_array().and_then(|l| l.iter().find(|s| s["name"] == name)).map(|s| s["id"].clone());
                if let Some(id) = id {
                    h.ask("tiling.openSetup", json!([id]));
                }
            }
            // saved window layouts (layout_actions)
            "Save Layout" => h.ask("tiling.saveLayout", json!(["", 0])),
            "Arrange Windows by App" => h.ask("tiling.arrange", json!(["smart"])),
            t if t.starts_with("Save Layout As: ") => h.ask("tiling.saveLayout", json!([&t["Save Layout As: ".len()..], 0])),
            t if t.starts_with("Restore Layout: ") => h.ask("tiling.restoreLayout", json!([&t["Restore Layout: ".len()..]])),
            _ => {}
        }
    }

    fn run(&mut self, h: &mut Host, key: &str) {
        let Some(r) = self.runs.get(key).cloned() else { return };
        match r {
            Run::Paste { id, image, text } => clipboard::paste(h, id.as_deref(), image.as_deref(), &text, false),
            Run::NotificationCenter => h.ask("panels.show", json!(["notificationCenter"])),
            Run::AppStore(app) => h.ask("panels.openAppStore", if app.is_null() { json!([]) } else { json!([app]) }),
            Run::OpenFile(p) => files::open(&h.cfg().clone(), &p),
            Run::Reopen(id) => h.ask("wm", json!(["reopen.open", id])),
            Run::Automation(id) => h.ask("automations.run", json!([id, "search"])),
            Run::PreviewShot(p, query) => {
                // (Quick Preview takes it once when it opens: LiveText.takeQuery)
                h.set_state("livetext.query", json!(query));
                h.ask("panels.quickLook", json!([p]));
            }
        }
    }
}

impl Service for SearchSvc {
    fn name(&self) -> &'static str {
        "Search"
    }
    fn calls(&self) -> &'static [&'static str] {
        &["search"]
    }
    fn start(&mut self, h: &mut Host) {
        h.st.shell.want("clipboard");
        h.st.shell.want("calendar");
        h.st.shell.want("clients");
    }
    /// The store answered (more of) the query Spotlight is showing: send it again
    fn settled(&mut self, h: &mut Host) {
        if self.store_q.is_empty() {
            return;
        }
        let quick = h.state("appstore.quick");
        let rev = quick["revision"].as_i64().unwrap_or(0);
        if quick["query"].as_str() == Some(self.store_q.as_str()) && rev != self.store_rev {
            self.store_rev = rev;
            let q = self.store_q.clone();
            self.query(h, &q);
        }
    }
    fn call(&mut self, h: &mut Host, call: &str, args: &Value) {
        match call {
            "search.query" => {
                let raw = args[0].as_str().unwrap_or("").to_string();
                self.store_ask(h, &raw, args[1].as_bool().unwrap_or(false));
                self.query(h, &raw);
            }
            "search.run" => self.run(h, args[0].as_str().unwrap_or("")),
            "search.action" => self.action(h, args[0].as_str().unwrap_or("")),
            // ">command" typed in the Rust search: run in a terminal
            "search.command" => {
                let cmd = args[0].as_str().unwrap_or("").trim().to_string();
                if !cmd.is_empty() {
                    h.ask("launch.terminal", json!([["sh", "-c", cmd], true]));
                }
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recently_closed_windows_by_name_or_all_of_them() {
        let list = json!([
            {"id": 3, "name": "Firefox", "title": "Rust docs"},
            {"id": 2, "name": "Files", "title": "Downloads"},
            {"id": 1, "name": "Calculator", "title": "Calculator"},
        ]);
        let ids = |q: &str| closed_matches(&list, q).iter().map(|c| c["id"].as_u64().unwrap()).collect::<Vec<_>>();
        // all of them, most recent first
        assert_eq!(ids("recently closed"), vec![3, 2, 1]);
        assert_eq!(ids("Recen"), vec![3, 2, 1]);
        assert_eq!(ids("reopen"), vec![3, 2, 1]);
        assert_eq!(ids("closed"), vec![3, 2, 1]);
        // by the app's name or the window's title
        assert_eq!(ids("fir"), vec![3]);
        assert_eq!(ids("docs"), vec![3]);
        assert_eq!(ids("calc"), vec![1]);
        // too short, or nothing like it
        assert!(ids("fi").is_empty());
        assert!(ids("zebra").is_empty());
        assert!(closed_matches(&json!(null), "recently closed").is_empty());
    }

    #[test]
    fn layout_actions_only_when_asked_and_named_as_typed() {
        let none = || -> Vec<String> { panic!("read only when asked") };
        assert!(layout_actions("fire", none).is_empty());
        assert!(layout_actions("la", none).is_empty());
        let titles = |q: &str| layout_actions(q, || vec!["Work".to_string()]).iter().map(|a| a["title"].as_str().unwrap().to_string()).collect::<Vec<_>>();
        assert_eq!(titles("lay"), vec!["Save Layout", "Arrange Windows by App", "Restore Layout: Work"]);
        assert_eq!(titles("save layout Deep Work")[0], "Save Layout As: Deep Work");
        assert_eq!(titles("arra")[1], "Arrange Windows by App");
    }

    #[test]
    fn usual_setups_when_asked_or_by_an_app() {
        let offer = json!([{"id": 1, "name": "Code, Firefox and Terminal"}, {"id": 2, "name": "Mail and Calendar"}]);
        let titles = |q: &str| setup_actions(q, &offer).iter().map(|a| a["title"].as_str().unwrap().to_string()).collect::<Vec<_>>();
        assert_eq!(titles("usual setup").len(), 2);
        assert_eq!(titles("setu").len(), 2);
        assert_eq!(titles("fire"), vec!["Open Usual Setup: Code, Firefox and Terminal"]);
        assert_eq!(titles("Term"), vec!["Open Usual Setup: Code, Firefox and Terminal"]);
        assert!(titles("").is_empty() && titles("fir").is_empty() && titles("weather").is_empty());
        assert!(setup_actions("usual", &Value::Null).is_empty());
    }

    #[test]
    fn automations_read_as_shortcuts() {
        let r = tessera_core::automations::rule_from(&json!({"id": "m1", "name": "Work", "trigger": {"kind": "manual", "phrase": "", "keys": ""}, "actions": [{"kind": "dnd", "on": true}, {"kind": "open", "app": "Code", "space": 2}]})).unwrap();
        assert_eq!(automation_line(&r, true), "Shortcut · turn Do Not Disturb on and open Code on space 2");
    }

    #[test]
    fn notes_lose_their_date_prefix() {
        assert_eq!(note_title("2026-10-27 1432 Call the bank"), "Call the bank");
        assert_eq!(note_title("Groceries"), "Groceries");
        // the quick note's own names (notes.rs file_name)
        assert_eq!(note_title("2026-10-27 093015123-ab12cd34 Call the bank"), "Call the bank");
        assert_eq!(note_title("2026-10-27 093015123 Call"), "Call");
        assert_eq!(note_title("2026-10-27 12 short"), "2026-10-27 12 short");
        assert_eq!(note_title("2026-10-27 093015123-ab12cd34"), "2026-10-27 093015123-ab12cd34");
    }
}
