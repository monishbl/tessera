//! Screen time (Rust only): a private record of your own app use, kept only
//! on this computer (tessera_core::screentime; host-desktop's screentime.rs
//! records it). Off until turned on, and the first time it's turned on it
//! says what it keeps. Today or this week: the time per hour (and per day),
//! the top apps, pickups, and this week against the last; then daily limits
//! per app, the bedtime reminder, and how long the record is kept, with
//! Clear all. The charts are Health's (settings-system.slint "chart") and
//! the app bars the energy rows' ("energy"), in both looks.

use super::super::super::model::{btn, Ctx, Opt, Page, Row};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use tessera_core::screentime::{self as st, Day};

const KEY: &str = "screentime.data";
const CLEARED: &str = "screentime.cleared";
/// The limit choices, in minutes (0: no limit)
const LIMITS: [u32; 10] = [0, 15, 30, 45, 60, 90, 120, 180, 240, 360];
const WEEKDAYS: [&str; 7] = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"];

/// The last 14 days, read off the UI thread
fn load() -> Value {
    let today = st::local_minute(tessera_core::util::now_ms()).0;
    let days = st::read_days(&st::dir(), &today, 14);
    json!({"today": today, "days": days.iter().map(|(d, day)| json!([d, day.to_json()])).collect::<Vec<_>>()})
}

fn days_of(v: &Value) -> Vec<(String, Day)> {
    v["days"].as_array().map(|a| a.iter().map(|x| (x[0].as_str().unwrap_or("").to_string(), Day::from_json(&x[1]))).collect()).unwrap_or_default()
}

/// The hour's name on the chart: "9 AM" or "09:00"
pub fn hour_label(h: usize, clock24: bool) -> String {
    if clock24 {
        format!("{h:02}:00")
    } else {
        let h12 = if h % 12 == 0 { 12 } else { h % 12 };
        format!("{h12} {}", if h < 12 { "AM" } else { "PM" })
    }
}

/// A minute of the day as the clock shows it
pub(crate) fn time_label(m: u16, clock24: bool) -> String {
    if clock24 {
        st::hm(m)
    } else {
        let h = (m / 60) as usize;
        let h12 = if h % 12 == 0 { 12 } else { h % 12 };
        format!("{h12}:{:02} {}", m % 60, if h < 12 { "AM" } else { "PM" })
    }
}

/// A chart's top: a round number of minutes above the most (in seconds)
pub fn top_of(most: u32) -> u32 {
    let m = most.div_ceil(60).max(1);
    for k in [1, 2, 5, 10, 15, 20, 30, 45, 60, 90, 120, 180, 240, 360, 480, 600, 720, 960, 1200, 1440] {
        if k >= m {
            return k * 60;
        }
    }
    1440 * 60
}

/// A bar chart row (settings-system.slint's "chart"): one bar a slot
fn chart(title: &str, value: String, bars: &[(String, u32)], low: String, high: String, first: bool, last: bool) -> Row {
    let top = top_of(bars.iter().map(|b| b.1).max().unwrap_or(0));
    let data: Vec<Opt> = bars.iter().map(|(says, s)| Opt::new("").num((*s as f32 / top as f32).clamp(0.0, 1.0)).detail(format!("{says}: {}", st::fmt_secs(*s))).style(0)).collect();
    let summary = format!("{title}: {value}. The most in one slot: {}", st::fmt_secs(bars.iter().map(|b| b.1).max().unwrap_or(0)));
    let mut r = Row::custom("system", "chart").data(data);
    r.label = title.into();
    r.value = value;
    r.text = st::fmt_secs(top);
    r.low = low;
    r.high = high;
    r.detail = summary;
    r.from = if first { 1.0 } else { 0.0 };
    r.to = if last { 1.0 } else { 0.0 };
    r
}

/// The apps' names (and their entries' ids as kept)
fn name_of(cx: &Ctx, id: &str) -> String {
    cx.shell.get::<crate::services::apps::Apps>().and_then(|a| a.by_id(id)).map(|e| e.name.clone()).filter(|n| !n.is_empty()).unwrap_or_else(|| id.to_string())
}

/// Ranked (app, seconds) over several days
fn ranked(days: &[&Day]) -> Vec<(String, u32)> {
    let mut m: BTreeMap<String, u32> = BTreeMap::new();
    for d in days {
        for (a, s) in d.ranked() {
            *m.entry(a).or_insert(0) += s;
        }
    }
    let mut v: Vec<(String, u32)> = m.into_iter().collect();
    v.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
    v
}

fn limit_words(m: u32) -> String {
    if m == 0 {
        "No limit".into()
    } else {
        st::fmt_minutes(m)
    }
}

pub fn page(cx: &mut Ctx, p: &mut Page) {
    p.title = String::new();
    cx.want("apps");
    let enabled = cx.b("screentime.enabled");
    let seen = cx.b("screentime.introSeen");
    let explaining = cx.local_b("screentime.explain") && !enabled;

    // ── On or off ──
    let toggle = cx.on(move |cx, _| {
        if enabled {
            cx.set("screentime.enabled", false);
        } else if !seen {
            cx.local_set("screentime.explain", true);
        } else {
            cx.set("screentime.enabled", true);
            cx.local.remove(KEY);
        }
    });
    let g = p.group("");
    g.footer(if enabled { "Recording while the screen is unlocked and you're using it. Kept only on this computer; nothing is sent anywhere." } else { "Off: nothing is recorded." });
    g.row(Row::new("Screen time").detail("A private record of the apps you use").icon("hourglass-medium").switch(enabled || explaining, toggle));
    if explaining {
        let answer = cx.on(|cx, a| {
            cx.local_set("screentime.explain", false);
            if a.i == 1 {
                cx.set("screentime.introSeen", true);
                cx.set("screentime.enabled", true);
                cx.local.remove(KEY);
            }
        });
        p.group("What Screen time keeps")
            .row(Row::text("Which app is in front, minute by minute, and when you unlock. Only while the screen is unlocked and you're using it: the lock, sleep and 2 minutes away stop the clock."))
            .row(Row::text("It stays on this computer, in a private folder (~/.local/share/tessera/screentime). No AI and no cloud ever see it. You can clear it at any time."))
            .row(Row::new("").buttons(vec![btn("Not now"), btn("Turn on").primary()], answer));
    }

    // (the files gone: read again now, not beside the clearing, which showed
    // the old report until Settings was opened again)
    if cx.local.remove(CLEARED).is_some() {
        cx.local.remove(KEY);
    }
    let v = cx.once(KEY, load);
    let days = days_of(&v);
    let has_data = days.iter().any(|(_, d)| d.total() > 0 || !d.pickups.is_empty());
    let c24 = cx.clock24();

    // ── The report ──
    if (enabled || has_data) && !explaining {
        if v.is_null() {
            p.group("").row(Row::new("Reading the record…").spinner());
        } else {
            report(cx, p, &days, c24, enabled);
        }
    }

    // ── Limits ──
    if enabled {
        limits(cx, p, &days);
    }

    // ── Bedtime ──
    bedtime(cx, p, c24);

    // ── The record ──
    let keep = st::keep_days(cx.i("screentime.keepDays"));
    let ki = st::KEEP_CHOICES.iter().position(|k| *k == keep).unwrap_or(1) as i32;
    let keep_id = cx.on(|cx, a| {
        if let Some(k) = st::KEEP_CHOICES.get(a.i.max(0) as usize) {
            cx.set_num("screentime.keepDays", *k as f64);
        }
    });
    let clear = cx.on(|cx, _| {
        if cx.confirmed("screentime.clear", "Press Clear all again: every day recorded goes") {
            // (the host drops what's waiting to be written; the files go here too)
            tessera_core::shell::ask("screentime.clear", json!([]));
            cx.spawn(CLEARED, || json!(st::clear_all(&st::dir())));
            cx.toast("Screen time cleared", None);
        }
    });
    p.group("Record")
        .footer("Older days are removed by themselves.")
        .row(Row::new("Keep").segmented(&["7 days", "30 days", "90 days"], ki, keep_id))
        .row(Row::new("Clear all").detail("Removes every day recorded").button("Clear all", clear).danger().enabled(has_data));
}

fn report(cx: &mut Ctx, p: &mut Page, days: &[(String, Day)], c24: bool, enabled: bool) {
    let n = days.len();
    if n == 0 {
        return;
    }
    let today = &days[n - 1];
    let week: Vec<&Day> = days[n.saturating_sub(7)..].iter().map(|x| &x.1).collect();
    let last_week: Vec<&Day> = days[..n.saturating_sub(7)].iter().map(|x| &x.1).collect();
    let week_total: u32 = week.iter().map(|d| d.total()).sum();
    let last_total: u32 = last_week.iter().map(|d| d.total()).sum();

    let range = cx.local_s("screentime.range");
    let weekly = range == "week";
    let rid = cx.on(|cx, a| cx.local_set("screentime.range", if a.i == 1 { "week" } else { "today" }));
    p.group("").row(Row::new("Show").segmented(&["Today", "This week"], weekly as i32, rid));

    let hours = |ds: &[&Day]| -> Vec<(String, u32)> {
        let mut h = [0u32; 24];
        for d in ds {
            for (i, s) in d.hours(None).iter().enumerate() {
                h[i] += s;
            }
        }
        h.iter().enumerate().map(|(i, s)| (hour_label(i, c24), *s)).collect()
    };

    let (apps, pickups, pick_detail) = if !weekly {
        let total = today.1.total();
        let bars = hours(&[&today.1]);
        p.group("Today").row(chart("By hour", st::fmt_secs(total), &bars, hour_label(0, c24), hour_label(23, c24), true, true));
        let first = today.1.pickups.iter().min().map(|m| format!("First at {}", time_label(*m, c24))).unwrap_or_else(|| "None yet today".into());
        (today.1.ranked(), today.1.pickups.len(), first)
    } else {
        let per_day: Vec<(String, u32)> = days[n.saturating_sub(7)..].iter().map(|(d, day)| (WEEKDAYS[st::weekday(d)].to_string(), day.total())).collect();
        let low = per_day.first().map(|x| x.0.clone()).unwrap_or_default();
        let hours_w = hours(&week);
        p.group("This week")
            .footer(format!("{} · {}", format!("Last week {}", st::fmt_secs(last_total)), st::change_words(week_total, last_total)))
            .row(chart("By day", st::fmt_secs(week_total), &per_day, low, "Today".into(), true, false))
            .row(chart("By hour", format!("{} a day on average", st::fmt_secs(week_total / 7)), &hours_w, hour_label(0, c24), hour_label(23, c24), false, true));
        let picks: usize = week.iter().map(|d| d.pickups.len()).sum();
        (ranked(&week), picks, format!("About {} a day", (picks as f64 / 7.0).round() as i64))
    };

    // ── Top apps ──
    let limits = st::Settings::from_cfg(&json!({"screentime": {"limits": cx.get("screentime.limits")}})).limits;
    let most = apps.first().map(|a| a.1).unwrap_or(1).max(1);
    let g = p.group(if weekly { "Top apps this week" } else { "Top apps today" });
    if apps.is_empty() {
        g.row(Row::new(if enabled { "Nothing yet" } else { "Nothing recorded" }).detail(if enabled { "Apps show up here as you use them" } else { "Screen time is off" }));
    }
    let names: Vec<(String, u32, String)> = apps.iter().take(8).map(|(a, s)| (a.clone(), *s, name_of(cx, a))).collect();
    for (a, s, name) in names {
        let mut detail = st::fmt_secs(s);
        if let Some(l) = limits.get(&a) {
            detail = format!("{detail} · Limit {} a day", st::fmt_minutes(*l));
        }
        g.row(Row::new(name).detail(detail).ctl("system", "energy", String::new()).num(s as f32 / most as f32));
    }

    // ── Pickups, and last week ──
    let g = p.group("Pickups");
    g.row(Row::new(if weekly { "Unlocks this week" } else { "Unlocks today" }).detail(pick_detail).value(pickups.to_string()));
    if !weekly {
        g.row(Row::new("This week").detail(st::change_words(week_total, last_total)).value(st::fmt_secs(week_total)));
    }
}

fn limits(cx: &mut Ctx, p: &mut Page, days: &[(String, Day)]) {
    let saved = st::Settings::from_cfg(&json!({"screentime": {"limits": cx.get("screentime.limits")}})).limits;
    // (the apps with a limit, then this week's most used without one)
    let week: Vec<&Day> = days.iter().rev().take(7).map(|x| &x.1).collect();
    let mut apps: Vec<String> = saved.keys().cloned().collect();
    for (a, _) in ranked(&week) {
        if apps.len() >= 10 {
            break;
        }
        if !apps.contains(&a) {
            apps.push(a);
        }
    }
    let today = days.last().map(|x| &x.1);
    let g = p.group("Daily limits");
    g.footer("Five minutes before a limit, a notification. At the limit, a gentle card in the island: 15 more minutes, or ignore it for today. Apps are never closed.");
    if apps.is_empty() {
        g.row(Row::new("No apps yet").detail("Apps you use show up here, to give them a limit"));
    }
    let rows: Vec<(String, String)> = apps.iter().map(|a| (a.clone(), name_of(cx, a))).collect();
    for (app, name) in rows {
        let cur = saved.get(&app).copied().unwrap_or(0);
        let mut choices: Vec<u32> = LIMITS.to_vec();
        if !choices.contains(&cur) {
            choices.push(cur);
            choices.sort();
        }
        let labels: Vec<String> = choices.iter().map(|m| limit_words(*m)).collect();
        let index = choices.iter().position(|m| *m == cur).unwrap_or(0) as i32;
        let a2 = app.clone();
        let id = cx.on(move |cx, a| {
            let Some(m) = choices.get(a.i.max(0) as usize).copied() else { return };
            let mut l = st::Settings::from_cfg(&json!({"screentime": {"limits": cx.get("screentime.limits")}})).limits;
            if m == 0 {
                l.remove(&a2);
            } else {
                l.insert(a2.clone(), m);
            }
            cx.set("screentime.limits", st::limits_value(&l));
        });
        let detail = match today {
            Some(d) if cur > 0 && d.ignored.contains(&app) => "Ignored today".to_string(),
            Some(d) if cur > 0 && d.extra.get(&app).is_some_and(|x| *x > 0) => format!("{} more today", st::fmt_minutes(d.extra[&app])),
            _ => String::new(),
        };
        g.row(Row::new(name).detail(detail).choice(&labels, index, id));
    }
}

fn bedtime(cx: &mut Ctx, p: &mut Page, c24: bool) {
    let on = cx.b("screentime.bedtime");
    let t = cx.toggle("screentime.bedtime");
    // (every half hour)
    let times: Vec<u16> = (0..48).map(|i| i * 30).collect();
    let labels: Vec<String> = times.iter().map(|m| time_label(*m, c24)).collect();
    let (fi, fid) = time_pick(cx, "screentime.bedtimeFrom", 22 * 60 + 30, &times);
    let (ti, tid) = time_pick(cx, "screentime.bedtimeTo", 7 * 60, &times);
    let focus = cx.b("screentime.bedtimeFocus");
    let ft = cx.toggle("screentime.bedtimeFocus");
    let light = cx.b("screentime.bedtimeNightLight");
    let lt = cx.toggle("screentime.bedtimeNightLight");
    p.group("Bedtime")
        .footer("Once a night, during these hours, the island reminds you gently. Nothing is locked or closed. What turns on as bedtime starts can be turned off as usual.")
        .row(Row::new("Bedtime reminder").icon("moon-stars").switch(on, t))
        .row(Row::new("From").choice(&labels, fi, fid).visible(on))
        .row(Row::new("To").choice(&labels, ti, tid).visible(on))
        .row(Row::new("Turn on Sleep focus").detail("As bedtime starts, until it ends. Not when another focus mode is on").switch(focus, ft).visible(on))
        .row(Row::new("Turn on Night Light").detail("As bedtime starts").switch(light, lt).visible(on));
}

/// A time setting's place among `times`, and its action
pub(crate) fn time_pick(cx: &mut Ctx, key: &'static str, fallback: u16, times: &[u16]) -> (i32, String) {
    let cur = st::parse_hm(&cx.s(key)).unwrap_or(fallback);
    let i = times.iter().position(|m| *m == cur).map_or(-1, |i| i as i32);
    let ts = times.to_vec();
    let id = cx.on(move |cx, a| {
        if let Some(m) = ts.get(a.i.max(0) as usize) {
            cx.set(key, st::hm(*m));
        }
    });
    (i, id)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hours_read_as_the_clock() {
        assert_eq!(hour_label(0, false), "12 AM");
        assert_eq!(hour_label(13, false), "1 PM");
        assert_eq!(hour_label(9, true), "09:00");
        assert_eq!(time_label(22 * 60 + 30, false), "10:30 PM");
        assert_eq!(time_label(30, true), "00:30");
    }

    #[test]
    fn chart_tops_are_round() {
        assert_eq!(top_of(0), 60);
        assert_eq!(top_of(61), 120);
        assert_eq!(top_of(25 * 60), 30 * 60);
        assert_eq!(top_of(3600), 3600);
    }

    #[test]
    fn several_days_rank_together() {
        let mut a = Day::default();
        a.add("x", 1, 60);
        let mut b = Day::default();
        b.add("y", 1, 50);
        b.add("x", 2, 10);
        assert_eq!(ranked(&[&a, &b]), vec![("x".to_string(), 70), ("y".to_string(), 50)]);
    }
}
