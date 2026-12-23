//! Screen time's recorder, limits and bedtime nudge (Settings → Screen
//! time; the logic and the files are tessera_core::screentime). Nothing is
//! recorded until the user turns it on (`screentime.enabled`), and nothing
//! leaves this computer.
//!
//! Every 2 s: the front window's app (its class through the app index;
//! Tessera's own windows don't count), whether the screen is locked
//! (`locked`, host-shell's) and whether the user is idle (idle::SCREEN_TIME,
//! 2 minutes) go to the Recorder; its spans land in the day's minute
//! buckets, written at most once a minute (on a lane of their own, off the
//! UI thread), and on lock, on turning it off and on quit.
//!
//! A per-app daily limit: 5 minutes before it runs out a notification;
//! at the limit a gentle island card, "Time's up for <app>", with "15 more
//! minutes" and "Ignore today" (calls `screentime.more` / `screentime.ignore`).
//! The app is never closed. With the island off, a notification instead.
//!
//! Bedtime (`screentime.bedtime`, its own switch): once a night, during the
//! window, while the user is there, the island says it's bedtime. As the
//! window begins it can also turn on the Sleep focus mode until it ends
//! (`bedtimeFocus`, through focus.activate) and Night Light
//! (`bedtimeNightLight`, system.set), both off by default
//! (tessera_core::screentime::bedtime_start decides).
//!
//! Calls: screentime.more [app], screentime.ignore [app], screentime.clear
//! (Settings' Clear all: what's waiting to be written goes too).

use serde_json::{json, Value};
use std::collections::BTreeMap;
use tessera_core::host::{Host, Service};
use tessera_core::screentime::{self as st, Day, Due, Recorder, Settings};
use tessera_core::services::apps::Apps as Entries;
use tessera_core::services::clients::Windows;
use tessera_core::util::now_ms;
use tessera_core::work::Lane;

static LANE: Lane = Lane::new("screentime");
/// state.json's key for the night the bedtime reminder was shown for
const BED_SHOWN: &str = "bedtimeShown";

#[derive(Default)]
pub struct ScreenTime {
    rec: Recorder,
    /// what's counted and not written yet, by date
    pending: BTreeMap<String, Day>,
    /// today's file as last written (with `pending[today]`: today so far)
    cache: Day,
    today: String,
    last_flush: i64,
    was_on: bool,
    was_locked: bool,
    /// the date retention last ran for
    cleaned: String,
    /// the night (its start date) the bedtime reminder was shown for
    bed_shown: String,
    /// inside the bedtime window at the last look (None: Bedtime off, or
    /// not looked yet)
    bed_was_in: Option<bool>,
}

pub fn services() -> Vec<Box<dyn Service>> {
    vec![Box::new(ScreenTime::default())]
}

/// The front app's entry id ("" for none, or Tessera's own windows)
fn front(h: &Host) -> String {
    let Some(w) = h.st.shell.get::<Windows>() else { return String::new() };
    let Some(c) = w.active_client() else { return String::new() };
    // (no desktop entry: a game, an AppImage: counted by its class)
    let id = h.st.shell.get::<Entries>().and_then(|a| a.entry_for(&c.class)).map(|e| e.id.clone()).unwrap_or_else(|| c.class.clone());
    if tessera_core::wm::own_window(&id) {
        String::new()
    } else {
        id
    }
}

fn app_name(h: &Host, id: &str) -> (String, String) {
    match h.st.shell.get::<Entries>().and_then(|a| a.by_id(id)) {
        Some(e) if !e.name.is_empty() => (e.name.clone(), e.icon.clone()),
        _ => (id.to_string(), String::new()),
    }
}

impl ScreenTime {
    /// Today so far: as written, and what's waiting
    fn today_view(&self) -> Day {
        let mut d = self.cache.clone();
        if let Some(p) = self.pending.get(&self.today) {
            d.merge(p);
        }
        d
    }

    fn pend(&mut self, date: &str) -> &mut Day {
        self.pending.entry(date.to_string()).or_default()
    }

    /// What's waiting, written (merged into each day's file, on the lane;
    /// `wait`: before going on, as on quit)
    fn flush(&mut self, now: i64, wait: bool) {
        self.last_flush = now;
        if self.pending.is_empty() {
            return;
        }
        let pending = std::mem::take(&mut self.pending);
        if let Some(p) = pending.get(&self.today) {
            self.cache.merge(p);
        }
        let dir = st::dir();
        LANE.run(move || {
            for (date, add) in &pending {
                if let Err(e) = st::merge_into(&dir, date, add) {
                    eprintln!("tessera-ui: screen time: {date} not written ({e})");
                }
            }
        });
        if wait {
            LANE.flush(std::time::Duration::from_secs(2));
        }
    }

    /// A new day (or the first tick): its file read, the old days past keeping removed
    fn new_day(&mut self, date: &str, keep: u32) {
        self.today = date.to_string();
        let dir = st::dir();
        self.cache = st::load(&dir, date);
        if self.cleaned != date {
            self.cleaned = date.to_string();
            let d = date.to_string();
            LANE.run(move || {
                st::cleanup(&dir, &d, keep);
            });
        }
    }

    fn tick(&mut self, h: &mut Host) {
        let now = now_ms();
        let s = Settings::from_cfg(h.cfg());
        let locked = h.state("locked").as_bool().unwrap_or(false);
        let (date, minute) = st::local_minute(now);
        if s.enabled || s.bedtime {
            h.st.idle_set(tessera_core::idle::SCREEN_TIME, Some((st::IDLE_MS, true)));
        }
        let idle = h.st.shell.get::<tessera_core::idle::Idle>().is_some_and(|i| i.is(tessera_core::idle::SCREEN_TIME));

        if !s.enabled {
            if self.was_on {
                // (turned off: what's counted so far is kept, nothing after)
                let spans = self.rec.stop(now);
                st::spans_into(&mut self.pending, &spans, st::local_minute);
                self.flush(now, false);
                self.was_on = false;
            }
        } else {
            if !self.was_on || date != self.today {
                if self.was_on {
                    self.flush(now, false);
                }
                self.new_day(&date, s.keep_days);
                self.was_on = true;
            }
            let app = front(h);
            let step = self.rec.tick(&st::Now { ms: now, app: &app, idle, locked });
            st::spans_into(&mut self.pending, &step.spans, st::local_minute);
            if step.pickup {
                self.pend(&date).pickups.push(minute);
            }
            if (locked && !self.was_locked) || now - self.last_flush >= st::FLUSH_MS {
                self.flush(now, false);
            }
            if !locked && !idle && !s.limits.is_empty() {
                self.limits(h, &s, &app, now);
            }
        }
        self.was_locked = locked;

        if s.bedtime && !locked && !idle && st::in_bedtime(minute, s.bed_from, s.bed_to) {
            let night = st::night_of(&date, minute, s.bed_from, s.bed_to);
            if self.bed_shown != night {
                self.bed_shown = night.clone();
                // (once a night, even across a restart: in state.json, as that
                // night's file is only written while recording, 24 Dec)
                let shown = tessera_core::cfgfile::state_get(BED_SHOWN) == night.as_str() || s.enabled && (st::load(&st::dir(), &night).bedtime || self.pending.get(&night).is_some_and(|d| d.bedtime));
                if !shown {
                    self.bedtime(h);
                    tessera_core::cfgfile::set_state(BED_SHOWN, json!(night));
                    if s.enabled {
                        self.pend(&night).bedtime = true;
                    }
                }
            }
        }

        // As bedtime begins: Sleep and Night Light, when asked for
        let focus_on = h.state("focus.on").as_bool().unwrap_or(false);
        let start = st::bedtime_start(&s, self.bed_was_in, minute, focus_on);
        if let Some(ms) = start.focus_ms {
            h.ask("focus.activate", json!(["sleep", ms, false]));
        }
        if start.night_light {
            h.ask("system.set", json!(["nightLight", true]));
        }
        self.bed_was_in = s.bedtime.then(|| st::in_bedtime(minute, s.bed_from, s.bed_to));
    }

    /// The app in front, against its limit (only the one in use can run out)
    fn limits(&mut self, h: &mut Host, s: &Settings, app: &str, _now: i64) {
        let Some(&limit) = s.limits.get(app) else { return };
        let today = self.today.clone();
        let view = self.today_view();
        let used = view.app_secs(app);
        let allow = st::allowance(limit, &view, app);
        let (name, icon) = app_name(h, app);
        match st::due(used, limit, &view, app) {
            Due::Nothing => {}
            Due::Warn(left) => {
                self.pend(&today).warned.insert(app.to_string(), allow);
                let mins = left.div_ceil(60).max(1);
                let title = format!("{mins} minute{} left on {name}", if mins == 1 { "" } else { "s" });
                tessera_core::util::notify("Screen time", &icon, "normal", &title, &format!("Your daily limit for {name} is almost up."));
            }
            Due::TimesUp => {
                self.pend(&today).ended.insert(app.to_string(), allow);
                let sub = format!("You've used it for {} today", st::fmt_secs(used));
                if tessera_core::services::notify::model::island_on(h.cfg()) {
                    let color = tessera_core::theme::accent_hex("indigo", h.st.shell.look.dark);
                    h.ask(
                        "island.post",
                        json!([{"kind": "custom", "icon": "hourglass-medium", "title": format!("Time's up for {name}"), "subtitle": sub, "color": color,
                            "action": "15 more minutes", "onAction": {"call": "screentime.more", "args": [app]},
                            "action2": "Ignore today", "onAction2": {"call": "screentime.ignore", "args": [app]}}, 15000]),
                    );
                } else {
                    tessera_core::util::notify("Screen time", &icon, "normal", &format!("Time's up for {name}"), &format!("{sub}. Settings → Screen time can give it more."));
                }
            }
        }
    }

    fn bedtime(&mut self, h: &mut Host) {
        let (title, sub) = ("It's bedtime", "Time to wind down for the night");
        if tessera_core::services::notify::model::island_on(h.cfg()) {
            let color = tessera_core::theme::accent_hex("indigo", h.st.shell.look.dark);
            h.ask("island.post", json!([{"kind": "custom", "icon": "moon-stars", "title": title, "subtitle": sub, "color": color}, 8000]));
        } else {
            tessera_core::util::notify("Screen time", "", "low", title, sub);
        }
    }
}

impl Service for ScreenTime {
    fn name(&self) -> &'static str {
        "ScreenTimeRecord"
    }
    fn calls(&self) -> &'static [&'static str] {
        &["screentime"]
    }
    fn start(&mut self, h: &mut Host) {
        h.st.shell.want("clients");
        h.st.shell.want("apps");
    }
    fn every_second(&mut self, h: &mut Host, n: u64) {
        if n % 2 == 0 {
            self.tick(h);
        }
    }
    fn call(&mut self, h: &mut Host, call: &str, args: &Value) {
        let app = args.get(0).and_then(Value::as_str).unwrap_or("").to_string();
        let today = if self.today.is_empty() { st::local_minute(now_ms()).0 } else { self.today.clone() };
        match call {
            "screentime.more" if !app.is_empty() => {
                *self.pend(&today).extra.entry(app).or_insert(0) += st::MORE_MINUTES;
                self.flush(now_ms(), false);
            }
            "screentime.ignore" if !app.is_empty() => {
                self.pend(&today).ignored.insert(app);
                self.flush(now_ms(), false);
            }
            "screentime.clear" => {
                // (Settings removes the files too: here what's waiting goes, after anything queued)
                self.pending.clear();
                self.cache = Day::default();
                let dir = st::dir();
                LANE.run(move || {
                    st::clear_all(&dir);
                });
            }
            _ => {}
        }
        let _ = h;
    }
    fn quit(&mut self, _h: &mut Host) {
        if self.was_on {
            let now = now_ms();
            let spans = self.rec.stop(now);
            st::spans_into(&mut self.pending, &spans, st::local_minute);
            self.flush(now, true);
        }
    }
}
