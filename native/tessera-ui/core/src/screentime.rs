//! Screen time (Settings → Screen time): a private record of how long each
//! app was in front, kept only on this computer. Nothing here is sent
//! anywhere: no AI, no cloud.
//!
//! Off until the user turns it on (`screentime.enabled`, default false). On,
//! the front window's app (its class, through the app index) is counted in
//! minute buckets, only while the screen is unlocked and the user isn't
//! idle: the lock, sleep (a gap in the ticks) and 2 minutes without input
//! (ext-idle-notify, idle::SCREEN_TIME; a playing video's inhibitor counts as
//! use) stop the counting. Each unlock is a pickup.
//!
//! One small file a day in ~/.local/share/tessera/screentime/
//! (YYYY-MM-DD.json, 0600, the folder 0700): per app, its minutes as flat
//! [minute of the day, seconds, …] pairs, the pickups' minutes, and the
//! day's limit answers ("15 more minutes", "Ignore today") and which alerts
//! were given. 30 days are kept (7, 30 or 90: `screentime.keepDays`); Clear
//! all removes every file.
//!
//! The recorder is host-desktop's (screentime.rs); Settings reads the files.
//! Everything here is plain logic over numbers and files, unit-tested.

use serde_json::{json, Map, Value};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

/// 2 minutes without input stops the clock (idle::SCREEN_TIME's watch)
pub const IDLE_MS: u32 = 120_000;
/// A gap this long between the 2-second ticks was a sleep: not counted
pub const GAP_MS: i64 = 15_000;
/// The counted time goes into the day's buckets at least this often
pub const FLUSH_MS: i64 = 60_000;
/// The notification before a limit runs out
pub const WARN_SECS: u32 = 300;
/// "15 more minutes"
pub const MORE_MINUTES: u32 = 15;
/// What keepDays may be (anything else reads as 30)
pub const KEEP_CHOICES: [u32; 3] = [7, 30, 90];

// ── The settings ────────────────────────────────────────────────────────

#[derive(Clone, Debug, PartialEq)]
pub struct Settings {
    pub enabled: bool,
    pub keep_days: u32,
    /// app id -> minutes a day (from `screentime.limits`: "app=minutes")
    pub limits: BTreeMap<String, u32>,
    pub bedtime: bool,
    /// minutes of the day
    pub bed_from: u16,
    pub bed_to: u16,
    /// as bedtime starts: the Sleep focus mode until it ends, and Night Light
    pub bed_focus: bool,
    pub bed_night_light: bool,
}

impl Settings {
    pub fn from_cfg(cfg: &Value) -> Self {
        let enabled = cfg["screentime"]["enabled"].as_bool().unwrap_or(false);
        let keep = cfg["screentime"]["keepDays"].as_i64().unwrap_or(30);
        let bedtime = cfg["screentime"]["bedtime"].as_bool().unwrap_or(false);
        let from = cfg["screentime"]["bedtimeFrom"].as_str().unwrap_or("22:30");
        let to = cfg["screentime"]["bedtimeTo"].as_str().unwrap_or("07:00");
        let limits = cfg["screentime"]["limits"].as_array().map(|l| parse_limits(l.iter().filter_map(Value::as_str))).unwrap_or_default();
        Settings {
            enabled,
            keep_days: keep_days(keep),
            limits,
            bedtime,
            bed_from: parse_hm(from).unwrap_or(22 * 60 + 30),
            bed_to: parse_hm(to).unwrap_or(7 * 60),
            bed_focus: cfg["screentime"]["bedtimeFocus"].as_bool().unwrap_or(false),
            bed_night_light: cfg["screentime"]["bedtimeNightLight"].as_bool().unwrap_or(false),
        }
    }
}

/// 7, 30 or 90 (anything else: 30)
pub fn keep_days(n: i64) -> u32 {
    KEEP_CHOICES.iter().copied().find(|k| *k as i64 == n).unwrap_or(30)
}

/// "firefox=60" lines as app -> minutes (a bad line, or 0 minutes, skipped)
pub fn parse_limits<'a>(lines: impl Iterator<Item = &'a str>) -> BTreeMap<String, u32> {
    let mut m = BTreeMap::new();
    for l in lines {
        if let Some((app, min)) = l.rsplit_once('=') {
            if let Ok(min) = min.trim().parse::<u32>() {
                if min > 0 && !app.trim().is_empty() {
                    m.insert(app.trim().to_string(), min.min(24 * 60));
                }
            }
        }
    }
    m
}

/// The limits as the setting keeps them
pub fn limits_value(m: &BTreeMap<String, u32>) -> Value {
    Value::Array(m.iter().map(|(a, n)| Value::from(format!("{a}={n}"))).collect())
}

/// "22:30" -> minutes of the day
pub fn parse_hm(s: &str) -> Option<u16> {
    let (h, m) = s.trim().split_once(':')?;
    let (h, m) = (h.parse::<u16>().ok()?, m.parse::<u16>().ok()?);
    (h < 24 && m < 60).then_some(h * 60 + m)
}

/// Minutes of the day as "22:30"
pub fn hm(minutes: u16) -> String {
    format!("{:02}:{:02}", minutes / 60 % 24, minutes % 60)
}

// ── A day ───────────────────────────────────────────────────────────────

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Day {
    /// app -> minute of the day -> seconds in front (at most 60)
    pub apps: BTreeMap<String, BTreeMap<u16, u8>>,
    /// the minute of each unlock
    pub pickups: Vec<u16>,
    /// minutes added to an app's limit today ("15 more minutes")
    pub extra: BTreeMap<String, u32>,
    /// "Ignore today"
    pub ignored: BTreeSet<String>,
    /// the allowance (limit + extra, minutes) the 5-minute notice was given for
    pub warned: BTreeMap<String, u32>,
    /// the allowance the "Time's up" card was shown for
    pub ended: BTreeMap<String, u32>,
    /// the bedtime reminder for the night that starts on this day was shown
    pub bedtime: bool,
}

impl Day {
    /// `secs` more for `app` in `minute` (a bucket holds a minute at most)
    pub fn add(&mut self, app: &str, minute: u16, secs: u32) {
        if app.is_empty() || secs == 0 || minute >= 24 * 60 {
            return;
        }
        let b = self.apps.entry(app.to_string()).or_default().entry(minute).or_insert(0);
        *b = (*b as u32 + secs).min(60) as u8;
    }
    pub fn app_secs(&self, app: &str) -> u32 {
        self.apps.get(app).map_or(0, |m| m.values().map(|s| *s as u32).sum())
    }
    pub fn total(&self) -> u32 {
        self.apps.values().flat_map(|m| m.values()).map(|s| *s as u32).sum()
    }
    /// Seconds in each hour of the day (one app, or all with None)
    pub fn hours(&self, app: Option<&str>) -> [u32; 24] {
        let mut h = [0u32; 24];
        for (a, m) in &self.apps {
            if app.is_some_and(|x| x != a) {
                continue;
            }
            for (min, s) in m {
                h[(*min / 60) as usize % 24] += *s as u32;
            }
        }
        h
    }
    /// (app, seconds), most first (ties by name)
    pub fn ranked(&self) -> Vec<(String, u32)> {
        let mut v: Vec<(String, u32)> = self.apps.keys().map(|a| (a.clone(), self.app_secs(a))).filter(|x| x.1 > 0).collect();
        v.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
        v
    }
    pub fn is_empty(&self) -> bool {
        *self == Day::default()
    }

    /// Another record of the same day added in: the seconds added (capped at
    /// a minute a bucket), the pickups after these, the extra minutes added,
    /// the answers and alerts given kept
    pub fn merge(&mut self, o: &Day) {
        for (a, m) in &o.apps {
            for (min, s) in m {
                self.add(a, *min, *s as u32);
            }
        }
        self.pickups.extend(o.pickups.iter().copied());
        for (a, n) in &o.extra {
            *self.extra.entry(a.clone()).or_insert(0) += n;
        }
        self.ignored.extend(o.ignored.iter().cloned());
        for (a, n) in &o.warned {
            let e = self.warned.entry(a.clone()).or_insert(0);
            *e = (*e).max(*n);
        }
        for (a, n) in &o.ended {
            let e = self.ended.entry(a.clone()).or_insert(0);
            *e = (*e).max(*n);
        }
        self.bedtime |= o.bedtime;
    }

    pub fn to_json(&self) -> Value {
        let mut o = Map::new();
        o.insert("v".into(), json!(1));
        let apps: Map<String, Value> = self
            .apps
            .iter()
            .filter(|(_, m)| !m.is_empty())
            .map(|(a, m)| (a.clone(), Value::Array(m.iter().flat_map(|(min, s)| [json!(min), json!(s)]).collect())))
            .collect();
        o.insert("apps".into(), Value::Object(apps));
        if !self.pickups.is_empty() {
            o.insert("pickups".into(), json!(self.pickups));
        }
        let nums = |m: &BTreeMap<String, u32>| Value::Object(m.iter().map(|(a, n)| (a.clone(), json!(n))).collect());
        if !self.extra.is_empty() {
            o.insert("extra".into(), nums(&self.extra));
        }
        if !self.ignored.is_empty() {
            o.insert("ignored".into(), json!(self.ignored));
        }
        if !self.warned.is_empty() {
            o.insert("warned".into(), nums(&self.warned));
        }
        if !self.ended.is_empty() {
            o.insert("ended".into(), nums(&self.ended));
        }
        if self.bedtime {
            o.insert("bedtime".into(), json!(true));
        }
        Value::Object(o)
    }

    /// A day from its file's JSON (whatever doesn't read is left out)
    pub fn from_json(v: &Value) -> Day {
        let mut d = Day::default();
        if let Some(apps) = v["apps"].as_object() {
            for (a, l) in apps {
                let Some(l) = l.as_array() else { continue };
                for p in l.chunks(2) {
                    if let [m, s] = p {
                        if let (Some(m), Some(s)) = (m.as_u64(), s.as_u64()) {
                            if m < 24 * 60 {
                                d.add(a, m as u16, s.min(60) as u32);
                            }
                        }
                    }
                }
            }
        }
        d.pickups = v["pickups"].as_array().map(|l| l.iter().filter_map(Value::as_u64).filter(|m| *m < 24 * 60).map(|m| m as u16).collect()).unwrap_or_default();
        let nums = |k: &str| -> BTreeMap<String, u32> { v[k].as_object().map(|o| o.iter().filter_map(|(a, n)| n.as_u64().map(|n| (a.clone(), n.min(u32::MAX as u64) as u32))).collect()).unwrap_or_default() };
        d.extra = nums("extra");
        d.warned = nums("warned");
        d.ended = nums("ended");
        d.ignored = v["ignored"].as_array().map(|l| l.iter().filter_map(Value::as_str).map(String::from).collect()).unwrap_or_default();
        d.bedtime = v["bedtime"].as_bool().unwrap_or(false);
        d
    }
}

// ── Time: minutes, local days ───────────────────────────────────────────

/// A minute in the local time zone: its date ("2026-11-27") and minute of the day
pub fn local_minute(ms: i64) -> (String, u16) {
    let secs = ms.div_euclid(1000);
    let (y, mo, d, h, mi) = unsafe {
        let t = secs as libc::time_t;
        let mut tm: libc::tm = std::mem::zeroed();
        libc::localtime_r(&t, &mut tm);
        (tm.tm_year + 1900, tm.tm_mon + 1, tm.tm_mday, tm.tm_hour, tm.tm_min)
    };
    (format!("{y:04}-{mo:02}-{d:02}"), (h * 60 + mi) as u16)
}

/// "2026-11-27" as a day number (consecutive days differ by one; 0 is 1970-01-01)
pub fn day_number(date: &str) -> Option<i64> {
    let mut it = date.splitn(3, '-');
    let y: i64 = it.next()?.parse().ok()?;
    let m: i64 = it.next()?.parse().ok()?;
    let d: i64 = it.next()?.parse().ok()?;
    if !(1..=12).contains(&m) || !(1..=31).contains(&d) || date.len() != 10 {
        return None;
    }
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    Some(era * 146_097 + doe - 719_468)
}

/// A day number as "2026-11-27"
pub fn date_of(n: i64) -> String {
    let z = n + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + if m <= 2 { 1 } else { 0 };
    format!("{y:04}-{m:02}-{d:02}")
}

/// The `n` dates up to `today`, oldest first
pub fn dates_back(today: &str, n: usize) -> Vec<String> {
    let Some(t) = day_number(today) else { return Vec::new() };
    (0..n as i64).rev().map(|i| date_of(t - i)).collect()
}

/// The date before
pub fn yesterday(today: &str) -> String {
    day_number(today).map(|t| date_of(t - 1)).unwrap_or_default()
}

/// 0 = Monday … 6 = Sunday
pub fn weekday(date: &str) -> usize {
    // (day 0, 1970-01-01, was a Thursday)
    day_number(date).map_or(0, |n| (n + 3).rem_euclid(7) as usize)
}

/// A span of time, split into the local minutes it covers: (date, minute,
/// seconds). Seconds are whole wall-clock seconds, so spans that meet add up
/// exactly. `at` names the minute that starts at a time (local_minute; a
/// fixed zone in the tests).
pub fn split(from: i64, to: i64, at: impl Fn(i64) -> (String, u16)) -> Vec<(String, u16, u32)> {
    let mut out = Vec::new();
    if to <= from {
        return out;
    }
    let mut m = from.div_euclid(60_000);
    loop {
        let (start, end) = ((m * 60_000).max(from), ((m + 1) * 60_000).min(to));
        if end <= start {
            break;
        }
        let secs = end.div_euclid(1000) - start.div_euclid(1000);
        if secs > 0 {
            let (date, minute) = at(m * 60_000);
            out.push((date, minute, secs as u32));
        }
        m += 1;
    }
    out
}

// ── The recorder ────────────────────────────────────────────────────────

/// Time in front for one app, from..to (ms)
#[derive(Clone, Debug, PartialEq)]
pub struct Span {
    pub app: String,
    pub from: i64,
    pub to: i64,
}

/// What the recorder sees at a tick
pub struct Now<'a> {
    pub ms: i64,
    /// the front app's id ("" none, or one of Tessera's own windows)
    pub app: &'a str,
    pub idle: bool,
    pub locked: bool,
}

#[derive(Debug, Default, PartialEq)]
pub struct Step {
    pub spans: Vec<Span>,
    /// unlocked since the last tick
    pub pickup: bool,
}

/// Follows the front app and turns the time into spans: a span ends when
/// the app changes, the screen locks, the user goes idle, or a minute has
/// passed; a gap in the ticks (a sleep) isn't counted
#[derive(Debug, Default)]
pub struct Recorder {
    app: String,
    since: i64,
    last_tick: i64,
    was_locked: Option<bool>,
}

impl Recorder {
    pub fn tick(&mut self, n: &Now) -> Step {
        let mut out = Step::default();
        if self.last_tick > 0 && n.ms - self.last_tick > GAP_MS {
            // (asleep since the last tick: the time up to it counts, the gap doesn't)
            self.close(self.last_tick, &mut out.spans);
            self.since = n.ms;
        }
        self.last_tick = n.ms;
        if self.was_locked == Some(true) && !n.locked {
            out.pickup = true;
        }
        self.was_locked = Some(n.locked);
        let want = if n.idle || n.locked { "" } else { n.app };
        if want != self.app {
            self.close(n.ms, &mut out.spans);
            self.app = want.to_string();
            self.since = n.ms;
        } else if !self.app.is_empty() && n.ms - self.since >= FLUSH_MS {
            self.close(n.ms, &mut out.spans);
        }
        out
    }

    /// Stop counting (turned off, quitting): what's counted so far
    pub fn stop(&mut self, ms: i64) -> Vec<Span> {
        let mut v = Vec::new();
        let at = if self.last_tick > 0 && ms - self.last_tick > GAP_MS { self.last_tick } else { ms };
        self.close(at, &mut v);
        *self = Recorder::default();
        v
    }

    /// The app being counted ("" none)
    pub fn counting(&self) -> &str {
        &self.app
    }

    fn close(&mut self, at: i64, out: &mut Vec<Span>) {
        if !self.app.is_empty() && at > self.since {
            out.push(Span { app: self.app.clone(), from: self.since, to: at });
        }
        self.since = at;
    }
}

/// Spans into days (date -> the seconds added), through `at`
pub fn spans_into(days: &mut BTreeMap<String, Day>, spans: &[Span], at: impl Fn(i64) -> (String, u16)) {
    for s in spans {
        for (date, minute, secs) in split(s.from, s.to, &at) {
            days.entry(date).or_default().add(&s.app, minute, secs);
        }
    }
}

// ── Limits ──────────────────────────────────────────────────────────────

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Due {
    Nothing,
    /// the notice: this many seconds are left
    Warn(u32),
    /// the "Time's up" card
    TimesUp,
}

/// The minutes allowed today: the limit and any "15 more minutes"
pub fn allowance(limit_min: u32, day: &Day, app: &str) -> u32 {
    limit_min + day.extra.get(app).copied().unwrap_or(0)
}

/// What an app with a limit is due now, given its seconds today and the
/// day's answers and alerts so far (each alert once for each allowance)
pub fn due(used_secs: u32, limit_min: u32, day: &Day, app: &str) -> Due {
    if limit_min == 0 || day.ignored.contains(app) {
        return Due::Nothing;
    }
    let allow = allowance(limit_min, day, app);
    let allow_secs = allow * 60;
    if used_secs >= allow_secs {
        return if day.ended.get(app) == Some(&allow) { Due::Nothing } else { Due::TimesUp };
    }
    // (5 minutes before; an allowance of 5 minutes or less has no notice)
    if allow_secs > WARN_SECS && used_secs + WARN_SECS >= allow_secs && day.warned.get(app) != Some(&allow) {
        return Due::Warn(allow_secs - used_secs);
    }
    Due::Nothing
}

// ── Bedtime ─────────────────────────────────────────────────────────────

/// Within the bedtime window (it may run past midnight); none when from == to
pub fn in_bedtime(minute: u16, from: u16, to: u16) -> bool {
    if from == to {
        false
    } else if from < to {
        minute >= from && minute < to
    } else {
        minute >= from || minute < to
    }
}

/// What bedtime's start turns on (Settings → Screen time's two switches)
#[derive(Clone, Debug, Default, PartialEq)]
pub struct BedtimeStart {
    /// the Sleep focus mode, for this long (ms: until bedtime ends)
    pub focus_ms: Option<i64>,
    pub night_light: bool,
}

/// What to turn on now that bedtime may have started: only as the window
/// begins (`was_in` false at the last look, in it now), not on the first
/// look after a start (a restart at midnight doesn't turn Sleep back on
/// after you turned it off), and never with Bedtime off. A focus mode
/// already on (yours) is left as it is; the Sleep mode runs until bedtime
/// ends.
pub fn bedtime_start(s: &Settings, was_in: Option<bool>, minute: u16, focus_on: bool) -> BedtimeStart {
    let now_in = in_bedtime(minute, s.bed_from, s.bed_to);
    if !s.bedtime || was_in != Some(false) || !now_in {
        return BedtimeStart::default();
    }
    let left = (s.bed_to as i64 - minute as i64).rem_euclid(1440);
    BedtimeStart {
        focus_ms: (s.bed_focus && !focus_on && left > 0).then_some(left * 60_000),
        night_light: s.bed_night_light,
    }
}

/// The date the night now in progress began on (today, or yesterday after midnight)
pub fn night_of(today: &str, minute: u16, from: u16, to: u16) -> String {
    if from > to && minute < to {
        yesterday(today)
    } else {
        today.to_string()
    }
}

// ── The files ───────────────────────────────────────────────────────────

/// ~/.local/share/tessera/screentime
pub fn dir() -> PathBuf {
    crate::util::xdg("XDG_DATA_HOME", ".local/share").join("tessera/screentime")
}

pub fn path(dir: &Path, date: &str) -> PathBuf {
    dir.join(format!("{date}.json"))
}

/// A day's record (empty when there's none, or it doesn't read)
pub fn load(dir: &Path, date: &str) -> Day {
    std::fs::read_to_string(path(dir, date)).ok().and_then(|s| serde_json::from_str::<Value>(&s).ok()).map(|v| Day::from_json(&v)).unwrap_or_default()
}

/// A day's record written whole, private to the user (0600, the folder 0700)
pub fn save(dir: &Path, date: &str, day: &Day) -> std::io::Result<()> {
    use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
    std::fs::create_dir_all(dir)?;
    let _ = std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700));
    let p = path(dir, date);
    // (made 0600 before anything is in it: write_atomic keeps a file's mode)
    if !p.exists() {
        std::fs::OpenOptions::new().write(true).create(true).mode(0o600).open(&p)?;
    }
    let _ = std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o600));
    crate::util::write_atomic(&p, day.to_json().to_string().as_bytes())
}

/// Adds `add` to the day's file (read, merged, written): the day as it is now
pub fn merge_into(dir: &Path, date: &str, add: &Day) -> std::io::Result<Day> {
    let mut d = load(dir, date);
    d.merge(add);
    save(dir, date, &d)?;
    Ok(d)
}

/// The file names (of the day files among `names`) older than `keep` days
/// before `today`: today and the keep-1 days before it stay. Other files,
/// and days after today (a clock set back), are left alone.
pub fn expired<'a>(names: impl Iterator<Item = &'a str>, today: &str, keep: u32) -> Vec<String> {
    let Some(t) = day_number(today) else { return Vec::new() };
    names
        .filter(|n| n.strip_suffix(".json").and_then(day_number).is_some_and(|d| t - d >= keep as i64))
        .map(String::from)
        .collect()
}

fn day_files(dir: &Path) -> Vec<String> {
    std::fs::read_dir(dir)
        .map(|r| r.filter_map(Result::ok).filter_map(|e| e.file_name().to_str().map(String::from)).filter(|n| n.strip_suffix(".json").and_then(day_number).is_some()).collect())
        .unwrap_or_default()
}

/// Removes the days past keeping: how many went
pub fn cleanup(dir: &Path, today: &str, keep: u32) -> usize {
    let names = day_files(dir);
    let gone = expired(names.iter().map(String::as_str), today, keep);
    gone.iter().filter(|n| std::fs::remove_file(dir.join(n)).is_ok()).count()
}

/// Clear all: every day's file
pub fn clear_all(dir: &Path) -> usize {
    day_files(dir).iter().filter(|n| std::fs::remove_file(dir.join(n)).is_ok()).count()
}

/// The `n` days up to `today`, oldest first
pub fn read_days(dir: &Path, today: &str, n: usize) -> Vec<(String, Day)> {
    dates_back(today, n).into_iter().map(|d| (d.clone(), load(dir, &d))).collect()
}

// ── Words ───────────────────────────────────────────────────────────────

/// "2h 5m", "45m", "Less than a minute" (0: "0m")
pub fn fmt_secs(s: u32) -> String {
    if s == 0 {
        return "0m".into();
    }
    let m = s / 60;
    if m == 0 {
        "Less than a minute".into()
    } else if m >= 60 {
        if m % 60 == 0 {
            format!("{}h", m / 60)
        } else {
            format!("{}h {}m", m / 60, m % 60)
        }
    } else {
        format!("{m}m")
    }
}

/// Minutes as "15 min", "1 h", "1 h 30 min"
pub fn fmt_minutes(m: u32) -> String {
    match (m / 60, m % 60) {
        (0, r) => format!("{r} min"),
        (h, 0) => format!("{h} h"),
        (h, r) => format!("{h} h {r} min"),
    }
}

/// This week against the last: the change in percent (None: nothing last week)
pub fn change(this: u32, last: u32) -> Option<i64> {
    (last > 0).then(|| ((this as f64 - last as f64) / last as f64 * 100.0).round() as i64)
}

/// The comparison in words
pub fn change_words(this: u32, last: u32) -> String {
    match change(this, last) {
        None => "Nothing to compare with last week yet".into(),
        Some(0) => "About the same as last week".into(),
        Some(p) if p > 0 => format!("{p}% more than last week"),
        Some(p) => format!("{}% less than last week", -p),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bedtime_turns_things_on_as_it_begins() {
        let cfg = |focus: bool, light: bool| json!({"screentime": {"bedtime": true, "bedtimeFrom": "22:30", "bedtimeTo": "07:00", "bedtimeFocus": focus, "bedtimeNightLight": light}});
        let s = Settings::from_cfg(&cfg(true, true));
        assert!(s.bed_focus && s.bed_night_light);
        // the window begins: Sleep until 07:00 (8.5 hours), Night Light on
        let at = 22 * 60 + 30;
        assert_eq!(bedtime_start(&s, Some(false), at, false), BedtimeStart { focus_ms: Some(510 * 60_000), night_light: true });
        // waking past the start (it was outside at the last look): until 07:00 from now
        assert_eq!(bedtime_start(&s, Some(false), 60, false).focus_ms, Some(360 * 60_000));
        // already inside, or the first look after a start: nothing
        assert_eq!(bedtime_start(&s, Some(true), at + 1, false), BedtimeStart::default());
        assert_eq!(bedtime_start(&s, None, at, false), BedtimeStart::default());
        // outside the window: nothing
        assert_eq!(bedtime_start(&s, Some(false), 12 * 60, false), BedtimeStart::default());
        // a focus mode of yours already on stays; Night Light still comes on
        assert_eq!(bedtime_start(&s, Some(false), at, true), BedtimeStart { focus_ms: None, night_light: true });
        // each switch on its own (both off by default)
        assert_eq!(bedtime_start(&Settings::from_cfg(&cfg(false, true)), Some(false), at, false), BedtimeStart { focus_ms: None, night_light: true });
        assert_eq!(bedtime_start(&Settings::from_cfg(&cfg(true, false)), Some(false), at, false).night_light, false);
        let d = Settings::from_cfg(&json!({"screentime": {"bedtime": true}}));
        assert!(!d.bed_focus && !d.bed_night_light);
        assert_eq!(bedtime_start(&d, Some(false), at, false), BedtimeStart::default());
        // Bedtime off: nothing, whatever the switches say
        let off = Settings { bedtime: false, ..s };
        assert_eq!(bedtime_start(&off, Some(false), at, false), BedtimeStart::default());
    }

    /// UTC minutes: day 0 is 1970-01-01
    fn utc(ms: i64) -> (String, u16) {
        let d = ms.div_euclid(86_400_000);
        (date_of(d), (ms.rem_euclid(86_400_000) / 60_000) as u16)
    }
    const DAY: i64 = 86_400_000;
    const T0: i64 = 20_000 * DAY; // (a midnight, UTC)

    #[test]
    fn dates_and_day_numbers_agree() {
        assert_eq!(day_number("1970-01-01"), Some(0));
        assert_eq!(date_of(0), "1970-01-01");
        for n in [-1000, 0, 59, 60, 365, 11_016, 20_000, 20_419, 30_000] {
            assert_eq!(day_number(&date_of(n)), Some(n));
        }
        assert_eq!(day_number("2024-03-01").unwrap() - day_number("2024-02-28").unwrap(), 2);
        assert_eq!(weekday("2026-11-27"), 4); // a Friday
        assert_eq!(weekday("2026-11-23"), 0); // a Monday
        assert_eq!(dates_back("2026-03-02", 3), vec!["2026-02-28", "2026-03-01", "2026-03-02"]);
        assert_eq!(day_number("nonsense"), None);
        assert_eq!(day_number("2026-13-01"), None);
    }

    #[test]
    fn a_span_fills_minute_buckets_exactly() {
        // 10:00:30 to 10:03:15: 30 s, 60, 60, 15
        let from = T0 + 10 * 3_600_000 + 30_000;
        let to = from + 2 * 60_000 + 45_000;
        let v = split(from, to, utc);
        let mins: Vec<(u16, u32)> = v.iter().map(|x| (x.1, x.2)).collect();
        assert_eq!(mins, vec![(600, 30), (601, 60), (602, 60), (603, 15)]);
        assert_eq!(v.iter().map(|x| x.2).sum::<u32>(), 165);
        // spans that meet add up to the whole, whatever the milliseconds
        let mid = from + 61_337;
        let a: u32 = split(from, mid, utc).iter().chain(split(mid, to, utc).iter()).map(|x| x.2).sum();
        assert_eq!(a, 165);
        assert!(split(to, from, utc).is_empty());
    }

    #[test]
    fn a_span_over_midnight_goes_to_both_days() {
        let from = T0 + DAY - 90_000;
        let mut days = BTreeMap::new();
        spans_into(&mut days, &[Span { app: "firefox".into(), from, to: from + 180_000 }], utc);
        let (d1, d2) = (date_of(20_000), date_of(20_001));
        assert_eq!(days[&d1].app_secs("firefox"), 90);
        assert_eq!(days[&d2].app_secs("firefox"), 90);
        assert_eq!(days[&d1].hours(None)[23], 90);
        assert_eq!(days[&d2].hours(None)[0], 90);
    }

    #[test]
    fn a_bucket_holds_a_minute_at_most() {
        let mut d = Day::default();
        d.add("a", 5, 50);
        d.add("a", 5, 50);
        assert_eq!(d.app_secs("a"), 60);
        d.add("", 6, 10);
        d.add("a", 24 * 60, 10);
        assert_eq!(d.total(), 60);
    }

    #[test]
    fn a_day_reads_back_as_written() {
        let mut d = Day::default();
        d.add("firefox", 600, 60);
        d.add("firefox", 601, 12);
        d.add("code", 1439, 60);
        d.pickups = vec![480, 610];
        d.extra.insert("firefox".into(), 15);
        d.ignored.insert("code".into());
        d.warned.insert("firefox".into(), 60);
        d.ended.insert("firefox".into(), 60);
        d.bedtime = true;
        let s = d.to_json().to_string();
        assert!(s.contains("\"firefox\":[600,60,601,12]"), "{s}");
        assert_eq!(Day::from_json(&serde_json::from_str(&s).unwrap()), d);
        assert_eq!(Day::from_json(&json!({"apps": {"x": [1, 99, 2]}, "pickups": [5000, 3]})).app_secs("x"), 60);
        assert!(Day::from_json(&Value::Null).is_empty());
        assert_eq!(d.ranked(), vec![("firefox".to_string(), 72), ("code".to_string(), 60)]);
    }

    #[test]
    fn merging_adds_time_and_keeps_answers() {
        let mut disk = Day::default();
        disk.add("a", 1, 40);
        disk.extra.insert("a".into(), 15);
        disk.warned.insert("a".into(), 60);
        let mut add = Day::default();
        add.add("a", 1, 40);
        add.add("b", 2, 10);
        add.pickups.push(3);
        add.extra.insert("a".into(), 15);
        add.warned.insert("a".into(), 75);
        disk.merge(&add);
        assert_eq!(disk.app_secs("a"), 60);
        assert_eq!(disk.app_secs("b"), 10);
        assert_eq!(disk.extra["a"], 30);
        assert_eq!(disk.warned["a"], 75);
        assert_eq!(disk.pickups, vec![3]);
    }

    fn now(ms: i64, app: &str, idle: bool, locked: bool) -> Now<'_> {
        Now { ms, app, idle, locked }
    }

    #[test]
    fn the_recorder_counts_the_front_app_and_flushes_each_minute() {
        let mut r = Recorder::default();
        let t = T0;
        assert!(r.tick(&now(t, "firefox", false, false)).spans.is_empty());
        let mut all = Vec::new();
        for i in 1..=35 {
            all.extend(r.tick(&now(t + i * 2000, "firefox", false, false)).spans);
        }
        // (a minute passed: one span of 60 s)
        assert_eq!(all, vec![Span { app: "firefox".into(), from: t, to: t + 60_000 }]);
        let s = r.tick(&now(t + 72_000, "code", false, false)).spans;
        assert_eq!(s, vec![Span { app: "firefox".into(), from: t + 60_000, to: t + 72_000 }]);
        assert_eq!(r.counting(), "code");
        assert_eq!(r.stop(t + 74_000), vec![Span { app: "code".into(), from: t + 72_000, to: t + 74_000 }]);
        assert_eq!(r.counting(), "");
    }

    #[test]
    fn idle_and_the_lock_stop_the_clock() {
        let mut r = Recorder::default();
        let t = T0;
        r.tick(&now(t, "firefox", false, false));
        // idle: the span ends there, nothing counted while idle
        assert_eq!(r.tick(&now(t + 10_000, "firefox", true, false)).spans, vec![Span { app: "firefox".into(), from: t, to: t + 10_000 }]);
        assert!(r.tick(&now(t + 12_000, "firefox", true, false)).spans.is_empty());
        assert_eq!(r.counting(), "");
        // back: counting again from the moment of return
        assert!(r.tick(&now(t + 14_000, "firefox", false, false)).spans.is_empty());
        // locked: ends; while locked nothing; the unlock is a pickup
        assert_eq!(r.tick(&now(t + 20_000, "firefox", false, true)).spans, vec![Span { app: "firefox".into(), from: t + 14_000, to: t + 20_000 }]);
        assert!(r.tick(&now(t + 22_000, "firefox", false, true)).spans.is_empty());
        let s = r.tick(&now(t + 24_000, "firefox", false, false));
        assert!(s.pickup && s.spans.is_empty());
        assert!(!r.tick(&now(t + 26_000, "firefox", false, false)).pickup);
        // no front app (the desktop, Tessera's own windows): not counted
        assert_eq!(r.tick(&now(t + 28_000, "", false, false)).spans, vec![Span { app: "firefox".into(), from: t + 24_000, to: t + 28_000 }]);
        assert!(r.tick(&now(t + 30_000, "", false, false)).spans.is_empty());
    }

    #[test]
    fn a_sleep_is_a_gap() {
        let mut r = Recorder::default();
        let t = T0;
        r.tick(&now(t, "firefox", false, false));
        r.tick(&now(t + 2000, "firefox", false, false));
        // an hour asleep, the same app in front after: only the 2 s before it
        let s = r.tick(&now(t + 3_602_000, "firefox", false, false)).spans;
        assert_eq!(s, vec![Span { app: "firefox".into(), from: t, to: t + 2000 }]);
        let s = r.tick(&now(t + 3_604_000, "code", false, false)).spans;
        assert_eq!(s, vec![Span { app: "firefox".into(), from: t + 3_602_000, to: t + 3_604_000 }]);
        // stopped long after the last tick: up to that tick only
        assert!(r.stop(t + 9_000_000).is_empty());
        // the first unlock seen isn't a pickup (no lock seen before it)
        let mut r = Recorder::default();
        assert!(!r.tick(&now(t, "a", false, false)).pickup);
    }

    #[test]
    fn limits_warn_five_minutes_before_then_say_times_up_once() {
        let mut d = Day::default();
        let lim = 60;
        assert_eq!(due(54 * 60, lim, &d, "a"), Due::Nothing);
        assert_eq!(due(55 * 60, lim, &d, "a"), Due::Warn(300));
        assert_eq!(due(57 * 60, lim, &d, "a"), Due::Warn(180));
        d.warned.insert("a".into(), 60);
        assert_eq!(due(57 * 60, lim, &d, "a"), Due::Nothing);
        assert_eq!(due(60 * 60, lim, &d, "a"), Due::TimesUp);
        d.ended.insert("a".into(), 60);
        assert_eq!(due(61 * 60, lim, &d, "a"), Due::Nothing);
        // 15 more minutes: a new allowance, its own notice and card
        d.extra.insert("a".into(), MORE_MINUTES);
        assert_eq!(allowance(lim, &d, "a"), 75);
        assert_eq!(due(65 * 60, lim, &d, "a"), Due::Nothing);
        assert_eq!(due(70 * 60, lim, &d, "a"), Due::Warn(300));
        assert_eq!(due(75 * 60, lim, &d, "a"), Due::TimesUp);
        // Ignore today: nothing more
        d.ignored.insert("a".into());
        assert_eq!(due(90 * 60, lim, &d, "a"), Due::Nothing);
        // no limit; a limit too short for a notice
        assert_eq!(due(999_999, 0, &Day::default(), "a"), Due::Nothing);
        assert_eq!(due(60, 5, &Day::default(), "a"), Due::Nothing);
        assert_eq!(due(300, 5, &Day::default(), "a"), Due::TimesUp);
    }

    #[test]
    fn settings_read_with_their_defaults() {
        let s = Settings::from_cfg(&json!({}));
        assert!(!s.enabled && !s.bedtime);
        assert_eq!((s.keep_days, s.bed_from, s.bed_to), (30, 22 * 60 + 30, 7 * 60));
        let s = Settings::from_cfg(&json!({"screentime": {"enabled": true, "keepDays": 90, "limits": ["firefox=60", "bad", "x=0", "org.app=a", "code = 30"], "bedtimeFrom": "23:00", "bedtimeTo": "nonsense"}}));
        assert!(s.enabled);
        assert_eq!(s.keep_days, 90);
        assert_eq!(s.limits.into_iter().collect::<Vec<_>>(), vec![("code".to_string(), 30), ("firefox".to_string(), 60)]);
        assert_eq!((s.bed_from, s.bed_to), (23 * 60, 7 * 60));
        assert_eq!(keep_days(12), 30);
        assert_eq!(keep_days(7), 7);
        let mut m = BTreeMap::new();
        m.insert("a=b".to_string(), 15);
        assert_eq!(parse_limits(limits_value(&m).as_array().unwrap().iter().filter_map(Value::as_str)), m);
    }

    #[test]
    fn bedtime_runs_past_midnight() {
        let (from, to) = (22 * 60 + 30, 7 * 60);
        assert!(in_bedtime(23 * 60, from, to));
        assert!(in_bedtime(3 * 60, from, to));
        assert!(!in_bedtime(12 * 60, from, to));
        assert!(!in_bedtime(7 * 60, from, to));
        assert!(in_bedtime(13 * 60, 13 * 60, 14 * 60));
        assert!(!in_bedtime(13 * 60, 13 * 60, 13 * 60));
        assert_eq!(night_of("2026-11-27", 3 * 60, from, to), "2026-11-26");
        assert_eq!(night_of("2026-11-27", 23 * 60, from, to), "2026-11-27");
        assert_eq!(parse_hm("7:05"), Some(425));
        assert_eq!(parse_hm("24:00"), None);
        assert_eq!(hm(425), "07:05");
    }

    #[test]
    fn retention_keeps_the_last_days() {
        let names = ["2026-11-27.json", "2026-11-21.json", "2026-11-20.json", "2026-10-01.json", "notes.txt", "2026-11-30.json", ".x.tmp"];
        let mut e = expired(names.iter().copied(), "2026-11-27", 7);
        e.sort();
        assert_eq!(e, vec!["2026-10-01.json", "2026-11-20.json"]);
        assert_eq!(expired(names.iter().copied(), "2026-11-27", 90), Vec::<String>::new());
        assert_eq!(expired(names.iter().copied(), "2026-11-27", 30), vec!["2026-10-01.json"]);
    }

    #[test]
    fn files_are_private_and_cleared() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("tessera-screentime-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut add = Day::default();
        add.add("firefox", 10, 30);
        merge_into(&dir, "2026-11-27", &add).unwrap();
        let d = merge_into(&dir, "2026-11-27", &add).unwrap();
        assert_eq!(d.app_secs("firefox"), 60);
        assert_eq!(load(&dir, "2026-11-27"), d);
        let mode = std::fs::metadata(path(&dir, "2026-11-27")).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
        save(&dir, "2026-10-01", &add).unwrap();
        std::fs::write(dir.join("keep.txt"), "x").unwrap();
        assert_eq!(cleanup(&dir, "2026-11-27", 30), 1);
        assert!(load(&dir, "2026-10-01").is_empty());
        assert_eq!(read_days(&dir, "2026-11-27", 2)[1].1.app_secs("firefox"), 60);
        assert_eq!(clear_all(&dir), 1);
        assert!(dir.join("keep.txt").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn words() {
        assert_eq!(fmt_secs(0), "0m");
        assert_eq!(fmt_secs(30), "Less than a minute");
        assert_eq!(fmt_secs(45 * 60), "45m");
        assert_eq!(fmt_secs(2 * 3600 + 300), "2h 5m");
        assert_eq!(fmt_secs(3600), "1h");
        assert_eq!(fmt_minutes(90), "1 h 30 min");
        assert_eq!(fmt_minutes(15), "15 min");
        assert_eq!(change_words(120, 100), "20% more than last week");
        assert_eq!(change_words(80, 100), "20% less than last week");
        assert_eq!(change_words(80, 0), "Nothing to compare with last week yet");
    }
}
