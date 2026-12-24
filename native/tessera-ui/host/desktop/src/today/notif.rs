//! Notifications.qml, the part that stays with the shell while the
//! notifications surface serves (it owns org.freedesktop.Notifications, the
//! banners, the list and Notification Center). Here: its list as it says it
//! (`{"src":"ui","kind":"notifications","list":[Note…]}`, reaching this as the
//! call `notifications`), what the shell does for each new one (the unread
//! count for the bell, the sound, the island's card, the call card), and
//! Notification Center's widgets (`{"to":"notifications","do":"widgets"}` and
//! `"calendar"`) with what it asks back (`{"kind":"nc","act":…}`, the call
//! `nc`). Hello, covered/osd and clear go to it as the QML sent them.
//!
//! Calls: notify [what, …] / notify.<what> (Settings: clearAll, play,
//! playStartup, setMode, addMode, removeMode, restoreMode, focusOn, focusOff,
//! installHyprbars), notifications (its list), nc (its acts).
//!
//! Differences: the island's duplicate checks (a notification about what the
//! island just said, or from the playing app, stays quiet) and "Only
//! important" over a fullscreen app are the island service's (the surface
//! says it does not do them either); the island's alert history in
//! Notification Center is passed through from the shell state
//! `island.history` when the island service says it (else none).

use super::calendar as calq;
use super::common::*;
use super::timers::{self, Timers};
use super::todos;
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashMap, HashSet};
use tessera_core::host::Host;
use tessera_core::services::apps::Apps;
use tessera_core::services::calendar::{self as cal, Calendar};
use tessera_core::services::notify::{manners, markup, model::Note};

/// What an island alert's buttons do (the island's `islandAct uid which`)
#[derive(Clone, Debug, Default)]
pub struct Acts {
    /// the card itself ("1"): the default action, else open Notification Center
    pub default: Option<Act>,
    /// the card's own buttons ("btn <i>")
    pub buttons: Vec<Act>,
}

#[derive(Clone, Debug)]
pub enum Act {
    /// invoke the notification's action (id, action key)
    Invoke(u32, String),
    /// Reply: open Notification Center on it
    Reply(u32),
    OpenCenter,
}

/// The notifications a Focus mode held (routed quiet) since `since` (ms),
/// still in the list
pub fn held_since(list: &[Note], since: i64) -> usize {
    if since <= 0 {
        return 0;
    }
    list.iter().filter(|n| n.route == "quiet" && n.at >= since).count()
}

/// Does the island hear of this one's progress? What reports any, when it's
/// new or moved. Not a passing one (transient), nor one a Focus mode or Do
/// Not Disturb keeps quiet
fn reports(was: Option<&Note>, n: &Note) -> bool {
    n.value >= 0 && !n.transient && n.route != "quiet" && was.map_or(true, |w| (w.value, &w.summary) != (n.value, &n.summary))
}

#[derive(Default)]
pub struct Notif {
    pub list: Vec<Note>,
    pub primed: bool,
    pub unread: i64,
    pub dismissed_here: HashSet<u32>,
    pub acts: HashMap<i64, Acts>,
    pub center_open: bool,
    pub last_shell: Value,
    pub last_widgets: String,
    pub last_calendar: String,
    /// the calendar range Notification Center asked for: (from, to, day) as "y-m-d"
    pub nc_cal: Option<(String, String, String)>,
    /// a to-do just deleted, offered back for a few seconds
    pub undo: Option<Value>,
    pub undo_at: i64,
    pub fine: bool,
    pub tab: i64,
    /// the count Settings → Notifications was last told (`notificationCount`)
    pub count_sent: Option<usize>,
    /// the calendar's item just deleted ({kind, item, title}), offered back for 8 s
    pub cal_undo: Option<Value>,
    pub cal_undo_at: i64,
    /// until then the calendar reads events.json itself (a write here shows
    /// at once, before the reader's next look at the file)
    pub cal_fresh_until: i64,
    /// when push_widgets last rebuilt the calendar, and whether an act asks
    /// for it sooner (it reads events.json and expands the month: not on
    /// every second nor on the stopwatch's 50 ms tick)
    pub cal_checked_at: i64,
    pub cal_dirty: bool,
}

/// How often an open Notification Center's calendar is looked at again
/// without an act (a sync, the day turning over)
const CAL_RECHECK_MS: i64 = 5000;

fn words_initials(s: &str) -> String {
    s.split_whitespace()
        .filter(|w| w.chars().next().is_some_and(|c| c.to_uppercase().ne(c.to_lowercase()) || c.is_ascii_digit()))
        .take(2)
        .filter_map(|w| w.chars().next())
        .flat_map(|c| c.to_uppercase())
        .collect()
}

/// "y-mm-dd" -> midnight (local) in ms
pub fn parse_day(s: &str) -> Option<i64> {
    let mut p = s.split('-').map(|x| x.parse::<i32>());
    let (y, m, d) = (p.next()?.ok()?, p.next()?.ok()?, p.next()?.ok()?);
    Some(cal::make(y, m - 1, d, 0, 0, 0))
}

fn key_of(ms: i64) -> String {
    let t = cal::local(ms);
    format!("{}-{:02}-{:02}", t.y, t.mo + 1, t.d)
}

/// What's going on that banners can stay quiet for (manners::Now's shell part)
fn going_on(h: &Host) -> Value {
    json!({
        "game": h.state("gameMode.on") == true,
        "sharing": manners::display_shared(h.state("privacy.screen")),
        "recording": h.state("recording")["on"] == true,
        "mirroring": h.state("mirroring")["active"] == true,
    })
}

impl Notif {
    pub fn start(&mut self, h: &mut Host) {
        self.primed = false;
        h.tell("notifications", json!({"do": "hello"}));
        self.last_shell = Value::Null;
        self.tell_shell(h);
    }

    /// Its banners hide under Notification Center and Control Center, move
    /// down while the OSD shows, and hear what's going on: a game, the
    /// screen shared, recorded or mirrored (core notify/manners.rs)
    pub fn tell_shell(&mut self, h: &mut Host) {
        let open = h.state("open").as_str().unwrap_or("").to_string();
        let mut shell = going_on(h);
        shell["do"] = json!("shell");
        shell["covered"] = json!(open == "notificationCenter" || open == "controlCenter");
        shell["osd"] = json!(h.state("panels.osdVisible").as_bool().unwrap_or(false));
        if shell != self.last_shell {
            self.last_shell = shell.clone();
            h.tell("notifications", shell);
        }
    }

    pub fn publish_unread(&self, h: &mut Host) {
        h.set_state("unread", json!(self.unread));
    }

    /// Notification Center opened or closed (the shell's state `open`)
    pub fn center_changed(&mut self, h: &mut Host, timers: &mut Timers) {
        let open = h.state("open").as_str() == Some("notificationCenter");
        if open == self.center_open {
            return;
        }
        self.center_open = open;
        if open {
            self.unread = 0;
            self.publish_unread(h);
            self.last_widgets.clear();
            self.last_calendar.clear();
        } else {
            self.set_fine(false, timers);
        }
    }

    pub fn set_fine(&mut self, on: bool, timers: &mut Timers) {
        if on == self.fine {
            return;
        }
        self.fine = on;
        timers.sw_fine = (timers.sw_fine + if on { 1 } else { -1 }).max(0);
    }

    // ── tessera-ui's list ───────────────────────────────────────────────

    /// The surface's list changed (`fromRust`); `dismissed`: the ids it
    /// says the user closed (the rest that left, the app or their time did)
    pub fn from_surface(&mut self, h: &mut Host, items: &Value, dismissed: &Value, calls: &mut super::calls::Calls) {
        self.dismissed_here.extend(dismissed_ids(dismissed));
        let new: Vec<Note> = items.as_array().map(|a| a.iter().filter_map(|x| serde_json::from_value::<Note>(x.clone()).ok()).collect()).unwrap_or_default();
        let old: HashSet<u32> = self.list.iter().map(|n| n.id).collect();
        let now_ids: HashSet<u32> = new.iter().map(|n| n.id).collect();
        // new ones, and live entries that got more urgent (live.rs: their
        // `alerted` moved): both pop up, with their sound; a quiet update doesn't
        let alerted: HashMap<u32, i64> = self.list.iter().map(|n| (n.id, n.alerted)).collect();
        let fresh: Vec<Note> = new.iter().filter(|n| alerted.get(&n.id).map_or(true, |&a| n.alerted > a)).cloned().collect();
        let gone: Vec<u32> = old.difference(&now_ids).copied().collect();
        // (one that says how far something is, the standard `value` hint: a
        // live activity in the island, one for all its updates; activity.rs)
        for n in new.iter().filter(|n| reports(self.list.iter().find(|o| o.id == n.id), n)) {
            h.ask("activity.note", json!([n.id, {"app": n.app_name, "title": n.summary, "value": n.value}]));
        }
        for n in self.list.iter().filter(|n| n.value >= 0 && gone.contains(&n.id)) {
            h.ask("activity.note", json!([n.id, null]));
        }
        self.list = new;
        // Settings → Notifications' "Clear All" row (RustBridgeNotify's notificationCount)
        if self.count_sent != Some(self.list.len()) {
            self.count_sent = Some(self.list.len());
            h.ask("settings.feed", serde_json::json!(["notify", {"notificationCount": self.list.len()}]));
        }
        // the lock screen's list (Lock.qml tellNotes): whoever serves them, the
        // lock shows them; it keeps the latest, so it's current when it locks
        let notes: Vec<Value> = self
            .list
            .iter()
            .filter(|n| !manners::app_off(n, h.cfg())) // (turned off: not there either)
            .map(|n| {
                let key = [&n.app_name, &n.desktop_entry].into_iter().find(|s| !s.is_empty()).cloned().unwrap_or_else(|| n.id.to_string());
                let icon = [&n.image, &n.app_icon, &n.desktop_entry].into_iter().find(|s| !s.is_empty()).cloned().unwrap_or_default();
                serde_json::json!({"key": key, "app": n.app_name, "icon": icon, "summary": n.summary, "body": n.body, "at": n.at})
            })
            .collect();
        h.tell("lock", serde_json::json!({"notes": notes}));
        for id in gone {
            let dismissed = self.dismissed_here.remove(&id);
            calls.note_gone(h, id, dismissed);
        }
        // (only for this list: an id left over must not mark a later one)
        self.dismissed_here.clear();
        let primed = self.primed;
        self.primed = true;
        if primed {
            for n in fresh {
                self.arrived(h, &n, calls);
            }
        }
    }

    /// What the shell does for a new one the surface received: the bell,
    /// and its sound, island card or call card (the banner is the surface's)
    fn arrived(&mut self, h: &mut Host, n: &Note, calls: &mut super::calls::Calls) {
        // (an app you turned off doesn't light the bell either)
        if !self.center_open && !manners::app_off(n, h.cfg()) {
            self.unread += 1;
            self.publish_unread(h);
        }
        let sound = |h: &mut Host| h.ask("sound.notify", serde_json::to_value(n).unwrap_or(Value::Null));
        match n.route.as_str() {
            "banner" => sound(h),
            // (the tour's own notes, host shell tour.rs: they're for Notification
            // Center, where they appear; the island is the tour's guide then)
            "island" if n.key.starts_with("tour.") && n.app_name == "Tessera" => {}
            "island" => {
                sound(h);
                // (the island on and armed: its card; else a banner)
                if tessera_core::services::notify::model::island_on(h.cfg()) {
                    self.to_island(h, n);
                } else {
                    h.tell("notifications", json!({"id": n.id, "do": "banner"}));
                }
            }
            "call" => {
                if !calls.ring(h, n) {
                    sound(h);
                    h.tell("notifications", json!({"id": n.id, "do": "banner"}));
                }
            }
            _ => {}
        }
    }

    /// Notifications.toIsland: the notification as a card in the island
    fn to_island(&mut self, h: &mut Host, n: &Note) {
        // (others can see the screen: only which app it's from; 24 Dec)
        let shown = if manners::hides(n, h.cfg(), &manners::Now::from_shell(&going_on(h))) { manners::hidden(n) } else { n.clone() };
        let n = &shown;
        let name = if n.summary.is_empty() { n.app_name.clone() } else { n.summary.clone() };
        let apps = h.st.shell.get::<Apps>();
        let entry_icon = apps.and_then(|a| a.entry_for(if n.desktop_entry.is_empty() { &n.app_name } else { &n.desktop_entry })).map(|e| e.icon.clone());
        let app_icon = if !n.app_icon.is_empty() { n.app_icon.clone() } else { entry_icon.unwrap_or_else(|| "dialog-information".into()) };
        let mut buttons: Vec<(String, Act)> = vec![];
        if n.has_inline_reply {
            buttons.push(("Reply".into(), Act::Reply(n.id)));
        }
        for a in n.actions.iter().filter(|a| a.id != "default" && a.id != "inline-reply" && !a.text.is_empty()) {
            buttons.push((a.text.clone(), Act::Invoke(n.id, a.id.clone())));
        }
        buttons.truncate(2);
        let def = n.actions.iter().find(|a| a.id == "default").map(|a| Act::Invoke(n.id, a.id.clone())).unwrap_or(Act::OpenCenter);
        let event = json!({
            "kind": "notification", "nid": n.id,
            "card": {
                "name": name, "time": "now", "text": markup::plain(&n.body), "initials": words_initials(&name),
                "avatar": n.image, "appIcon": app_icon,
                "buttons": buttons.iter().map(|(t, _)| json!({"text": t})).collect::<Vec<_>>(),
            },
        });
        let uid = island_post(h, event, 5000);
        self.acts.insert(uid, Acts { default: Some(def), buttons: buttons.into_iter().map(|(_, a)| a).collect() });
        // (the table is small: the oldest go)
        if self.acts.len() > 64 {
            let mut keys: Vec<i64> = self.acts.keys().copied().collect();
            keys.sort();
            for k in keys.iter().take(self.acts.len() - 64) {
                self.acts.remove(k);
            }
        }
    }

    /// `islandAct <uid> <which>` for an alert this made
    pub fn island_act(&mut self, h: &mut Host, uid: i64, which: &str) {
        let Some(acts) = self.acts.get(&uid).cloned() else { return };
        let act = match which {
            "1" => acts.default,
            w => w.strip_prefix("btn ").and_then(|i| i.parse::<usize>().ok()).and_then(|i| acts.buttons.get(i).cloned()),
        };
        match act {
            Some(Act::Invoke(id, key)) => h.tell("notifications", json!({"id": id, "do": "invoke", "action": key})),
            // Reply (Notifications.startReply): the notification's own banner in Notification Center, where its reply field is
            Some(Act::Reply(id)) => {
                h.tell("notifications", json!({"id": id, "do": "banner"}));
                h.ask("panels.show", json!(["notificationCenter"]));
            }
            Some(Act::OpenCenter) => h.ask("panels.show", json!(["notificationCenter"])),
            None => {}
        }
    }

    pub fn clear_all(&mut self, h: &mut Host) {
        if !self.list.is_empty() {
            h.tell("notifications", json!({"do": "clear"}));
        }
        self.unread = 0;
        self.publish_unread(h);
    }

    /// notify [what, …] / notify.<what>: Settings → Notifications
    pub fn settings_call(&mut self, h: &mut Host, call: &str, args: &Value) {
        let a = args_of(args);
        let (what, rest): (String, Vec<Value>) = match call.strip_prefix("notify.") {
            Some(w) => (w.to_string(), a),
            None => (a.first().and_then(Value::as_str).unwrap_or("").to_string(), a.into_iter().skip(1).collect()),
        };
        let rest = Value::Array(rest);
        match what.as_str() {
            "clearAll" => self.clear_all(h),
            // the quick-reply shortcut: the newest notification you can answer, in Notification Center
            "replyLatest" => match self.list.iter().rev().find(|n| n.has_inline_reply).map(|n| n.id) {
                Some(id) => {
                    h.tell("notifications", json!({"id": id, "do": "banner"}));
                    h.ask("panels.show", json!(["notificationCenter"]));
                }
                None => {
                    island_post(h, json!({"kind": "custom", "icon": "chat-circle", "title": "Nothing to reply to", "subtitle": "Messages you can answer from here show a Reply button", "color": "#5E5CE6"}), 3000);
                }
            },
            "play" => h.ask("sound.play", json!([arg_str(&rest, 0), true])),
            "playStartup" => h.ask("sound.playStartup", rest),
            "setMode" | "addMode" | "removeMode" | "restoreMode" | "focusOn" | "focusOff" => h.ask(&format!("focus.{what}"), rest),
            "installHyprbars" => {
                if let Some(s) = tessera_core::util::asset("shell/assets/scripts/install-hyprbars.sh") {
                    detached(&["sh", &s.to_string_lossy()]);
                }
            }
            // Settings → Windows → Learned setups: [what, …] (wm/setups.rs)
            "setups" => {
                let what = arg_str(&rest, 0);
                if ["saveSetup", "forgetSetup", "forgetApp", "neverPlace", "clearLearning"].contains(&what.as_str()) {
                    h.ask(&format!("tiling.{what}"), json!(rest.as_array().map(|a| a.iter().skip(1).cloned().collect::<Vec<_>>()).unwrap_or_default()));
                }
            }
            // Focus ended (wm/focusmodes.rs): how many it held, said once
            "focusHeld" => {
                let since = rest[1].as_f64().unwrap_or(0.0) as i64;
                if let Some(text) = crate::wm::focusmodes::held_text(held_since(&self.list, since), &arg_str(&rest, 0)) {
                    // (a moment later: the surface reads focus.json for each
                    // new one, and the mode's end is still being written)
                    std::thread::spawn(move || {
                        std::thread::sleep(std::time::Duration::from_millis(1500));
                        tessera_core::util::notify("Focus", "moon", "normal", &text, "They're in Notification Center.");
                    });
                }
            }
            other => eprintln!("tessera-ui: host: no notify call {other}"),
        }
    }

    // ── Notification Center's widgets ───────────────────────────────────

    /// The widgets' data while the panel is open (`rustWidgets`)
    pub fn widgets(&self, h: &Host, timers: &Timers, now: i64) -> Value {
        let focus_on = h.state("focus.on").as_bool().unwrap_or(false);
        let focus_name = h.state("focus.name").as_str().filter(|s| !s.is_empty()).unwrap_or("Focus").to_string();
        let laps: Vec<Value> = timers.laps.iter().enumerate().map(|(i, l)| json!({"name": format!("Lap {}", timers.laps.len() - i), "time": timers::format_ms(*l)})).collect();
        json!({
            "to": "notifications", "do": "widgets", "tab": self.tab,
            "focus": if focus_on { format!("{focus_name} is on") } else { String::new() },
            "alerts": alert_rows(h.state("island.list").as_array().map(Vec::as_slice).unwrap_or_default()),
            "todos": todos::rows(now),
            "undo": self.undo.as_ref().and_then(|u| u["text"].as_str()).unwrap_or(""),
            "timer": {"remaining": timers::format(timers.remaining), "phase": timers.phase, "progress": timers.progress(), "running": timers.running, "completed": timers.completed},
            "sw": {"elapsed": timers::format_ms(timers.sw_elapsed(now)), "running": timers.sw_running, "laps": laps},
        })
    }

    /// Sends the widgets (and the calendar) when they changed
    pub fn push_widgets(&mut self, h: &mut Host, timers: &Timers, now: i64) {
        if !self.center_open {
            return;
        }
        let w = self.widgets(h, timers, now);
        let s = w.to_string();
        if s != self.last_widgets {
            self.last_widgets = s;
            h.say(w);
        }
        if self.cal_dirty || self.last_calendar.is_empty() || now - self.cal_checked_at >= CAL_RECHECK_MS || now < self.cal_checked_at {
            self.cal_dirty = false;
            self.cal_checked_at = now;
            self.send_calendar(h);
        }
    }

    /// The days it shows ({from, to, day}): CalendarWidget's marks, everyDay
    /// and items
    pub fn send_calendar(&mut self, h: &mut Host) {
        if !self.center_open {
            return;
        }
        let Some((f, t, d)) = self.nc_cal.clone() else { return };
        let (Some(first), Some(to), Some(day)) = (parse_day(&f), parse_day(&t), parse_day(&d)) else { return };
        let Some(mut c) = h.st.shell.get::<Calendar>().cloned() else { return };
        if now() < self.cal_fresh_until {
            c.local = cal::read_local(&std::fs::read_to_string(calq::events_path()).unwrap_or_default());
        }
        let accent = h.st.shell.look.accent.clone();
        // (the accounts as they are now: a change made a moment ago shows)
        c.accounts = tessera_core::services::accounts::current();
        let target = cfg_get("google.newEventCalendar").as_str().unwrap_or("").to_string();
        let mut v = calendar_payload(&c, &todos::list(), &calq::local_raw(), calq::default_alert(), first, to, day, &accent, &target);
        v["undo"] = json!(self.cal_undo.as_ref().and_then(|u| u["title"].as_str()).unwrap_or(""));
        let s = v.to_string();
        if s != self.last_calendar {
            self.last_calendar = s;
            h.say(v);
        }
    }

    pub fn undo_expired(&mut self, now: i64) {
        if self.undo.is_some() && now - self.undo_at > 8000 {
            self.undo = None;
        }
        if self.cal_undo.is_some() && now - self.cal_undo_at > 8000 {
            self.cal_undo = None;
        }
    }
}

/// `{"to":"notifications","do":"calendar",…}` for the days Notification
/// Center shows (Notifications.sendCalendar)
#[allow(clippy::too_many_arguments)]
/// The island's history lines as Notification Center's Tessera cards
/// (center.rs Alert): the caption, glyph, detail and button it shows, and
/// a live entry's changes (core notify/live.rs) for its folded-out history
pub fn alert_rows(lines: &[Value]) -> Vec<Value> {
    lines
        .iter()
        .map(|l| {
            let kind = l["kind"].as_str().unwrap_or("");
            let caption = match kind {
                "battery" | "charging" => "Battery",
                "network" => "Network",
                "device" | "bluetooth" => "Bluetooth",
                "usb" => "USB",
                "audio" => "Sound",
                "display" | "displays" => "Displays",
                "sysupdate" => "Software Update",
                "temperature" | "resources" => "System",
                "recording" => "Screen Recording",
                "transfer" => "Transfers",
                "timer" => "Clock",
                "missedCall" => "Calls",
                _ => "Tessera",
            };
            let times = l["times"].as_i64().unwrap_or(1);
            let sub = l["subtitle"].as_str().unwrap_or("");
            // (a live entry lists its changes instead of counting them)
            let changes = l["changes"].as_array().map_or(0, Vec::len);
            let detail = if times > 1 && changes <= 1 { if sub.is_empty() { format!("{times} times") } else { format!("{sub} · {times} times") } } else { sub.to_string() };
            json!({
                "hid": l["hid"], "kind": caption, "glyph": l["icon"].as_str().unwrap_or("bell"), "color": l["color"].as_str().unwrap_or("#8E8E93"),
                "picture": l["picture"].as_str().unwrap_or(""), "title": l["title"].as_str().unwrap_or(""), "detail": detail, "at": l["at"],
                "act": l["actLabel"].as_str().unwrap_or(""), "changes": l["changes"].as_array().cloned().unwrap_or_default(),
            })
        })
        .collect()
}

#[allow(clippy::too_many_arguments)]
pub fn calendar_payload(c: &Calendar, todo_list: &[todos::Item], raw: &[Value], default_alert: i64, first: i64, to: i64, day: i64, accent: &str, new_target: &str) -> Value {
    let list = c.between(first, to);
    let daily = calq::daily_in(&list, first, to);
    let mut marks: BTreeMap<String, (Vec<String>, i64, Vec<Value>, i64)> = BTreeMap::new();
    for e in &list {
        if daily.contains_key(&calq::series_of(e)) {
            continue;
        }
        let end = if e.all_day { e.end - 1 } else { e.end };
        // (clamped to the days asked for: an event from 1900 to 9999 is not
        // walked day by day)
        let d0 = cal::day_bounds(e.start).0.max(cal::day_bounds(first).0);
        let endd = cal::day_bounds(end.max(e.start)).0.min(cal::day_bounds(to.max(first)).0);
        let mut d = d0;
        while d <= endd {
            let color = if e.color.is_empty() { accent.to_string() } else { e.color.clone() };
            let m = marks.entry(key_of(d)).or_default();
            if !m.0.contains(&color) {
                m.0.push(color);
            }
            d = cal::day_bounds(d).1;
        }
    }
    for t in todo_list.iter().filter(|t| t.due != 0 && !t.done) {
        marks.entry(key_of(t.due)).or_default().1 += 1;
    }
    // (with what the editor needs: its fields, and whether it's yours to change)
    let event = |e: &cal::Event| {
        let name = calq::name_of(c, e);
        let id = e.key.strip_prefix("local:");
        let r = id.and_then(|id| raw.iter().find(|r| r["id"].as_str() == Some(id)));
        // (an account's: yours to change where its calendar lets you; a
        // repeating Google one asks "this or all?")
        let account = !e.account.is_empty();
        let mine = id.is_some() || (account && e.writable);
        let info = if mine {
            String::new()
        } else if account && e.recurring && e.key.starts_with("cloud:") {
            format!("{}\nFrom {} ({}). Change repeating events on your phone or on the web.", calq::time_text(e), name, e.account)
        } else if account {
            format!("{}\nFrom {} ({}). You can view this calendar but not change it.", calq::time_text(e), name, e.account)
        } else {
            format!("{}\nFrom {}, a subscribed calendar (read-only).", calq::time_text(e), if name.is_empty() { "a calendar" } else { &name })
        };
        // (a video meeting's link in it: its Join button, tessera_core::weblink)
        // (the call its calendar attached first: Google's Meet, Outlook's Teams)
        let meeting = tessera_core::weblink::event_meeting(&e.conference, &e.location, r.and_then(|r| r["notes"].as_str()).unwrap_or(&e.notes));
        json!({"kind": "event", "title": e.title, "sub": format!("{}{}", calq::time_text(e), if name.is_empty() { String::new() } else { format!(" · {name}") }),
               "link": meeting.as_ref().map_or("", |m| m.url.as_str()), "service": meeting.as_ref().map_or("", |m| m.service),
               "color": if e.color.is_empty() { accent.to_string() } else { e.color.clone() }, "key": e.key,
               "day": key_of(e.start), "allDay": e.all_day, "start": hm(e.start), "end": hm(e.end),
               "alert": r.and_then(|r| r["alert"].as_i64()).or(e.alert).unwrap_or(default_alert),
               "notes": r.and_then(|r| r["notes"].as_str()).unwrap_or(&e.notes),
               "location": e.location, "editable": mine, "movable": mine, "recurring": account && e.recurring && e.writable, "account": account, "info": info,
               "calLine": if account { format!("{name} · {}", e.account) } else { String::new() }})
    };
    let todo = |t: &todos::Item| {
        json!({"kind": "todo", "title": t.text, "sub": format!("To-do{}", if t.all_day { String::new() } else { format!(" · {}", hm(t.due)) }), "done": t.done, "key": t.key,
               "day": key_of(t.due), "allDay": t.all_day, "start": if t.all_day { String::new() } else { hm(t.due) }, "editable": true, "movable": true})
    };
    let on = |d: i64| -> Vec<todos::Item> { todo_list.iter().filter(|t| t.due >= cal::day_bounds(d).0 && t.due < cal::day_bounds(d).1).cloned().collect() };
    // (the week: a few of what's on each day, then "+N more")
    if (to - first) as f64 / calq::DAY as f64 <= 7.5 {
        let mut d = first;
        while d < to {
            let evs = calq::events_on(c, d);
            let tds: Vec<todos::Item> = on(d).into_iter().filter(|t| !t.done).collect();
            let mut lines: Vec<Value> = evs.iter().take(4).map(event).collect();
            lines.extend(tds.iter().take(3).map(todo));
            let more = (evs.len() + tds.len()) as i64 - lines.len() as i64;
            let m = marks.entry(key_of(d)).or_default();
            m.2 = lines;
            m.3 = more;
            d = cal::day_bounds(d).1;
        }
    }
    let marks: serde_json::Map<String, Value> = marks
        .into_iter()
        .map(|(k, (colors, todos, lines, more))| {
            let mut m = json!({"colors": colors, "todos": todos});
            if !lines.is_empty() || more != 0 {
                m["lines"] = json!(lines);
                m["more"] = json!(more);
            }
            (k, m)
        })
        .collect();
    let mut items: Vec<Value> = calq::events_on(c, day).iter().map(event).collect();
    items.extend(on(day).iter().map(todo));
    // (where a new event can go: this computer, or an account's calendar you
    // can change; the last one chosen first, as Settings keeps it)
    let mut targets = vec![json!({"value": "", "label": "This computer"})];
    targets.extend(c.accounts.targets.iter().map(|t| json!({"value": t.value, "label": t.label})));
    let target = c.accounts.target(new_target).map_or(("", "This computer"), |t| (t.value.as_str(), t.label.as_str()));
    json!({"to": "notifications", "do": "calendar", "marks": marks, "everyDay": daily.values().cloned().collect::<Vec<_>>().join(", "), "items": items,
           "targets": targets, "target": target.0, "targetLabel": target.1, "defaultAlert": default_alert})
}

/// The ids in the surface's `dismissed` (closed by the user: audit #481)
pub fn dismissed_ids(v: &Value) -> HashSet<u32> {
    v.as_array().map(|a| a.iter().filter_map(Value::as_u64).filter_map(|x| u32::try_from(x).ok()).collect()).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    #[test]
    fn held_counts_the_quiet_ones_since_focus_came_on() {
        use tessera_core::services::notify::model::Note;
        let n = |route: &str, at: i64| Note { route: route.into(), at, ..Default::default() };
        let list = vec![n("quiet", 50), n("quiet", 100), n("banner", 120), n("quiet", 150), n("island", 200)];
        assert_eq!(super::held_since(&list, 100), 2);
        assert_eq!(super::held_since(&list, 10), 3);
        assert_eq!(super::held_since(&list, 0), 0); // (no start known: nothing said)
        assert_eq!(super::held_since(&list, 500), 0);
    }

    #[test]
    fn island_lines_as_cards() {
        use serde_json::json;
        let lines = vec![
            json!({"hid": 3, "kind": "battery", "icon": "battery-warning", "title": "Low battery", "subtitle": "10% left · plug in soon", "color": "#FF453A", "at": 9, "times": 2, "act": false, "actLabel": "",
                "changes": [{"at": 1, "text": "Low battery · 20% left"}, {"at": 9, "text": "Low battery · 10% left"}]}),
            json!({"hid": 4, "kind": "usb", "icon": "usb", "title": "Keyboard", "subtitle": "Connected", "at": 5, "times": 3, "act": true, "actLabel": "Open"}),
        ];
        let r = super::alert_rows(&lines);
        assert_eq!((r[0]["kind"].as_str(), r[0]["glyph"].as_str(), r[0]["detail"].as_str()), (Some("Battery"), Some("battery-warning"), Some("10% left · plug in soon")));
        assert_eq!(r[0]["changes"].as_array().unwrap().len(), 2);
        assert_eq!((r[1]["detail"].as_str(), r[1]["act"].as_str()), (Some("Connected · 3 times"), Some("Open")));
    }

    use super::*;

    #[test]
    fn days_round_trip() {
        let d = parse_day("2026-11-06").unwrap();
        assert_eq!(key_of(d), "2026-11-06");
        assert!(parse_day("nope").is_none());
        assert_eq!(words_initials("maya chen"), "MC");
    }

    #[test]
    fn the_calendar_marks_days_and_todos() {
        let mut c = Calendar::default();
        let at = cal::make(2026, 10, 6, 9, 0, 0);
        c.local.push(cal::Local { id: "a".into(), title: "Dentist".into(), start: at, end: at + 3_600_000, all_day: false });
        let first = cal::make(2026, 10, 1, 0, 0, 0);
        let todo = todos::Item { key: "local/t".into(), text: "Pay".into(), done: false, due: cal::make(2026, 10, 7, 17, 0, 0), all_day: false };
        let raw = vec![json!({"id": "a", "alert": 30, "notes": "Bring card"})];
        let v = calendar_payload(&c, &[todo], &raw, 10, first, first + 30 * calq::DAY, at, "#0A84FF", "");
        assert_eq!(v["marks"]["2026-11-06"]["colors"][0], "#0A84FF");
        assert_eq!(v["marks"]["2026-11-07"]["todos"], 1);
        assert_eq!(v["items"][0]["title"], "Dentist");
        // (the editor's fields)
        assert_eq!(v["items"][0]["editable"], true);
        assert_eq!(v["items"][0]["alert"], 30);
        assert_eq!(v["items"][0]["notes"], "Bring card");
        assert_eq!(v["items"][0]["day"], "2026-11-06");
        assert_eq!(v["targets"][0]["label"], "This computer");
    }

    #[test]
    fn the_accounts_events_show_with_their_calendar_and_where_new_ones_can_go() {
        use std::sync::Arc;
        use tessera_core::services::accounts::{AccEvent, Data, Target, Times};
        let at = cal::make(2026, 10, 6, 9, 0, 0);
        let ev = |key: &str, provider: &str, account: &str, writable: bool, series: &str| AccEvent {
            key: key.into(),
            provider: provider.into(),
            account: account.into(),
            calendar: "Work".into(),
            color: "#0078d4".into(),
            title: key.into(),
            location: "Room 4".into(),
            notes: "Agenda".into(),
            // (Outlook's own Teams link on the Microsoft one)
            conference: if provider == "microsoft" { "https://teams.microsoft.com/l/meetup-join/19%3ameeting_x/0".into() } else { String::new() },
            writable,
            recurring: !series.is_empty(),
            series: series.into(),
            times: Times::Fixed { start: at, end: at + 1_800_000, all_day: false },
            source: json!({}),
        };
        let mut c = Calendar::default();
        c.accounts = Arc::new(Data {
            events: vec![ev("google:g:c:standup", "google", "jane@gmail.com", true, "s1"), ev("cloud:ms:m1", "microsoft", "Microsoft 365", false, "s2")],
            targets: vec![Target { value: "g|c".into(), label: "Work".into(), provider: "google".into() }],
            ..Default::default()
        });
        let first = cal::make(2026, 10, 1, 0, 0, 0);
        let v = calendar_payload(&c, &[], &[], 10, first, first + 30 * calq::DAY, at, "#0A84FF", "g|c");
        let items = v["items"].as_array().unwrap();
        let g = items.iter().find(|i| i["key"] == "google:g:c:standup").unwrap();
        assert_eq!((g["editable"].as_bool(), g["recurring"].as_bool(), g["account"].as_bool()), (Some(true), Some(true), Some(true)));
        assert_eq!((g["calLine"].as_str(), g["location"].as_str(), g["notes"].as_str(), g["color"].as_str()), (Some("Work · jane@gmail.com"), Some("Room 4"), Some("Agenda"), Some("#0078d4")));
        assert_eq!(g["sub"], format!("{} · Work", calq::time_text(&c.between(at, at + 1)[0])));
        let m = items.iter().find(|i| i["key"] == "cloud:ms:m1").unwrap();
        assert_eq!((m["editable"].as_bool(), m["movable"].as_bool(), m["recurring"].as_bool()), (Some(false), Some(false), Some(false)));
        assert!(m["info"].as_str().unwrap().ends_with("Change repeating events on your phone or on the web."));
        // (Join: the event's own call link; none, and none in its text: no button)
        assert_eq!((m["link"].as_str(), m["service"].as_str()), (Some("https://teams.microsoft.com/l/meetup-join/19%3ameeting_x/0"), Some("Teams")));
        assert_eq!(g["link"], "");
        assert_eq!(v["targets"][1]["value"], "g|c");
        assert_eq!((v["target"].as_str(), v["targetLabel"].as_str()), (Some("g|c"), Some("Work")));
    }

    #[test]
    fn dismissed_ids_say_who_closed_it() {
        use serde_json::json;
        // closed by the user: a ringing call's card left as declined, not missed
        assert_eq!(super::dismissed_ids(&json!([7, 9])), HashSet::from([7u32, 9]));
        // an older shell or surface says nothing: none (the app or time took them)
        assert!(super::dismissed_ids(&Value::Null).is_empty());
        assert!(super::dismissed_ids(&json!(["7", -1, 1u64 << 40])).is_empty());
    }
}
