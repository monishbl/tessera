//! The desktop Screen Time widget's figures, read from Screen time's own
//! record (tessera_core::screentime: one file a day in
//! ~/.local/share/tessera/screentime, written by host-desktop's
//! screentime.rs only while `screentime.enabled` is on). Nothing is counted
//! here: with Screen time off the widget says so, with a link to Settings →
//! Screen time. (Until 28 Nov this counted on its own, into state.json's
//! `screenTime`; those counts were dropped, not carried over.)

use serde_json::{json, Value};
use tessera_core::host::Host;
use tessera_core::screentime::{self as st, Day};
use tessera_core::services::apps::Apps as Entries;
use tessera_core::util::now_ms;

/// How often the files are read again (the recorder writes once a minute)
const READ_MS: i64 = 30_000;

#[derive(Default)]
pub struct ScreenTime {
    last_read: i64,
    was_on: bool,
    today: String,
    days: Vec<(String, Day)>,
}

/// The feed's `screenTime` from the last 7 days (oldest first, today
/// last): `enabled`, today's total, the week's totals (a weekday letter
/// each) and today's top three apps (`name(id)`: its name and icon)
pub fn feed_of(enabled: bool, days: &[(String, Day)], name: impl Fn(&str) -> (String, String)) -> Value {
    if !enabled {
        return json!({"enabled": false, "total": 0, "week": [], "apps": []});
    }
    const LETTERS: [&str; 7] = ["M", "T", "W", "T", "F", "S", "S"];
    let week: Vec<Value> = days.iter().map(|(d, day)| json!({"label": LETTERS[st::weekday(d) % 7], "seconds": day.total()})).collect();
    let today = days.last().map(|x| &x.1);
    let apps: Vec<Value> = today
        .map(|t| t.ranked())
        .unwrap_or_default()
        .into_iter()
        .take(3)
        .map(|(id, s)| {
            let (n, icon) = name(&id);
            json!({"id": id, "name": n, "icon": icon, "seconds": s})
        })
        .collect();
    json!({"enabled": true, "total": today.map_or(0, Day::total), "week": week, "apps": apps})
}

impl ScreenTime {
    /// The feed's `screenTime` (the files read at most every 30 s, and at
    /// once when Screen time is turned on or the day changes)
    pub fn feed(&mut self, h: &Host) -> Value {
        let on = st::Settings::from_cfg(h.cfg()).enabled;
        let now = now_ms();
        if !on {
            self.was_on = false;
            self.days.clear();
            return feed_of(false, &[], |_| (String::new(), String::new()));
        }
        let (date, _) = st::local_minute(now);
        if !self.was_on || date != self.today || now - self.last_read >= READ_MS {
            self.was_on = true;
            self.today = date.clone();
            self.last_read = now;
            self.days = st::read_days(&st::dir(), &date, 7);
        }
        let entries = h.st.shell.get::<Entries>();
        feed_of(true, &self.days, |id| match entries.and_then(|x| x.by_id(id)) {
            Some(e) if !e.name.is_empty() => (e.name.clone(), e.icon.clone()),
            _ => (id.to_string(), id.to_string()),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn named(id: &str) -> (String, String) {
        (id.to_uppercase(), String::new())
    }

    #[test]
    fn off_says_off_and_shows_nothing() {
        let mut d = Day::default();
        d.add("firefox", 600, 60);
        let v = feed_of(false, &[("2026-11-28".into(), d)], named);
        assert_eq!(v["enabled"], false);
        assert_eq!(v["total"], 0);
        assert_eq!(v["apps"], json!([]));
        assert_eq!(v["week"], json!([]));
    }

    #[test]
    fn on_reads_the_record_today_last() {
        let mut a = Day::default();
        a.add("code", 60, 30);
        let mut t = Day::default();
        t.add("firefox", 600, 60);
        t.add("firefox", 601, 60);
        t.add("code", 602, 45);
        t.add("files", 603, 10);
        t.add("kitty", 604, 5);
        // (2026-11-27 a Friday, 2026-11-28 a Saturday)
        let v = feed_of(true, &[("2026-11-27".into(), a), ("2026-11-28".into(), t)], named);
        assert_eq!(v["enabled"], true);
        assert_eq!(v["total"], 180);
        assert_eq!(v["week"], json!([{"label": "F", "seconds": 30}, {"label": "S", "seconds": 180}]));
        let apps: Vec<&str> = v["apps"].as_array().unwrap().iter().map(|a| a["id"].as_str().unwrap()).collect();
        assert_eq!(apps, vec!["firefox", "code", "files"]);
        assert_eq!(v["apps"][0]["name"], "FIREFOX");
        assert_eq!(v["apps"][0]["seconds"], 120);
    }

    #[test]
    fn nothing_recorded_yet() {
        let v = feed_of(true, &[], named);
        assert_eq!(v["enabled"], true);
        assert_eq!(v["total"], 0);
        assert_eq!(v["apps"], json!([]));
    }
}
