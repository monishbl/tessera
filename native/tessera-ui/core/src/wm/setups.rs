//! What Tessera learns of where you keep your apps (24 Dec), in the state
//! folder's learned-setups.json, on this computer only:
//!
//! - **Apps:** for each app, where it rested on each of the last few days it
//!   was used: the display, the other apps on that space, its place. One note
//!   a day (the day's last), so one evening is never a habit. `usual` says
//!   where an app belongs once nearly all of those days agree.
//! - **Setups:** apps that keep sharing a space (`offered` from SETUP_DAYS
//!   days on): the apps, their places, their display.
//!
//! A space is never remembered by its number: numbers change as spaces
//! close up. It's the display and what's on it (`resolve`). Bounded (APPS,
//! SETUPS, VISITS), and what isn't used for FORGET_DAYS is forgotten. No
//! window titles are kept.
//!
//! All pure but the file; host/desktop wm/setups.rs watches, places and asks.

use super::layouts::{Layout, SavedWin};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::PathBuf;

/// Days of use remembered for an app
pub const VISITS: usize = 5;
/// … and how many there must be before it has a usual place
pub const CLEAR_DAYS: usize = 3;
/// Days a setup must have been seen before it's offered
pub const SETUP_DAYS: usize = 3;
/// … within this many days
const SETUP_RECENT: i64 = 30;
/// Days of a setup remembered
const SETUP_KEEP: usize = 14;
/// At most this many apps and setups (the longest unused go first)
pub const APPS: usize = 80;
pub const SETUPS: usize = 12;
/// A setup has 2 to this many apps
pub const SETUP_APPS: usize = 6;
/// Offered at once
pub const OFFER: usize = 3;
/// Not used for this many days: forgotten
pub const FORGET_DAYS: i64 = 60;
/// A space counts once the same apps have been on it this long
pub const REST_MS: i64 = 5 * 60_000;

/// The day a time counts to: it starts at 4 in the morning, so an evening
/// past midnight is still one day
pub fn day_of(ms: i64) -> i64 {
    crate::util::local_day(ms / 1000 - 4 * 3600)
}

/// Where an app rested
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Place {
    /// the display's identity (spacemap's key_in), and its short name
    pub display: String,
    pub label: String,
    /// the other apps on that space, sorted
    pub with: Vec<String>,
    pub floating: bool,
    /// [x, y, w, h] as fractions of the display's usable area
    pub rect: [f64; 4],
    /// the snap layout it filled, "" none
    pub tile: String,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Visit {
    pub day: i64,
    pub place: Place,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AppRec {
    /// the desktop entry id, else the class
    pub app: String,
    /// the displays connected (their identities): docked and undocked are
    /// learned apart
    pub screens: Vec<String>,
    /// oldest first, one a day
    pub visits: Vec<Visit>,
}

/// An app of a setup, and the days it was part of it
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Member {
    pub win: SavedWin,
    pub days: Vec<i64>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Setup {
    pub id: u64,
    pub display: String,
    pub label: String,
    /// the days it was seen, oldest first
    pub days: Vec<i64>,
    pub members: Vec<Member>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Learned {
    pub version: u32,
    pub apps: Vec<AppRec>,
    pub setups: Vec<Setup>,
}

/// Where an app usually is
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Usual {
    pub display: String,
    pub label: String,
    /// the apps it's usually with
    pub with: Vec<String>,
    /// usually on a space of its own
    pub alone: bool,
    /// Some(true) floating, Some(false) tiled, None now one, now the other
    pub floating: Option<bool>,
    /// its place, when it keeps one
    pub rect: Option<[f64; 4]>,
    pub tile: String,
}

/// A regular space as it is now (or was seen, for learning)
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Space {
    pub id: i32,
    pub display: String,
    pub label: String,
    /// its display shows it
    pub shown: bool,
    /// its windows; `app` the entry id, else the class
    pub wins: Vec<SavedWin>,
}

impl Space {
    /// How many of these apps are on it
    fn has_of(&self, apps: &[String]) -> usize {
        apps.iter().filter(|a| self.wins.iter().any(|w| same(&w.app, a))).count()
    }
    /// The apps on it, each once, sorted
    pub fn apps(&self) -> Vec<String> {
        let set: BTreeSet<&String> = self.wins.iter().map(|w| &w.app).filter(|a| !a.is_empty()).collect();
        set.into_iter().cloned().collect()
    }
}

/// Classes many unrelated programs share: nothing is learned of them
pub fn generic(app: &str) -> bool {
    let a = app.to_lowercase();
    a.is_empty() || a == "electron" || a.strip_prefix("electron").is_some_and(|r| r.chars().all(|c| c.is_ascii_digit())) || ["java", "wine", "explorer.exe", "python", "python3", "steam_proton", "xwayland", "gjs"].contains(&a.as_str()) || a.starts_with("sun-awt-")
}

/// Two places alike: each edge within 8% of the area
pub fn near(a: [f64; 4], b: [f64; 4]) -> bool {
    (0..4).all(|i| (a[i] - b[i]).abs() < 0.08)
}

fn same(a: &str, b: &str) -> bool {
    a.eq_ignore_ascii_case(b)
}

fn area(w: &SavedWin) -> f64 {
    w.rect[2] * w.rect[3]
}

/// One window per app, its largest, in the order given
fn mains(wins: &[SavedWin]) -> Vec<&SavedWin> {
    let mut out: Vec<&SavedWin> = Vec::new();
    for w in wins.iter().filter(|w| !generic(&w.app)) {
        match out.iter_mut().find(|o| same(&o.app, &w.app)) {
            Some(o) if area(o) < area(w) => *o = w,
            Some(_) => {}
            None => out.push(w),
        }
    }
    out
}

impl Learned {
    // ── learning ──

    /// Where an app rested today: the day's last place is what counts.
    /// Whether anything changed.
    pub fn note_app(&mut self, app: &str, screens: &[String], place: Place, day: i64) -> bool {
        if generic(app) {
            return false;
        }
        let i = match self.apps.iter().position(|a| same(&a.app, app) && a.screens == screens) {
            Some(i) => i,
            None => {
                self.apps.push(AppRec { app: app.to_string(), screens: screens.to_vec(), visits: Vec::new() });
                self.apps.len() - 1
            }
        };
        let v = &mut self.apps[i].visits;
        // (the clock was set back: the days ahead of it are no days)
        v.retain(|x| x.day <= day);
        match v.last_mut() {
            Some(l) if l.day == day => {
                if l.place == place {
                    return false;
                }
                l.place = place;
            }
            _ => v.push(Visit { day, place }),
        }
        if v.len() > VISITS {
            v.drain(..v.len() - VISITS);
        }
        true
    }

    /// These apps rested together on a display's space today: the setup
    /// they're most like (3 of 5 apps the same), else a new one
    pub fn note_setup(&mut self, display: &str, label: &str, wins: &[SavedWin], day: i64) -> bool {
        let list = mains(wins);
        if list.len() < 2 || list.len() > SETUP_APPS {
            return false;
        }
        let alike = |s: &Setup| {
            let core = s.core();
            let both = core.iter().filter(|c| list.iter().any(|w| same(&w.app, &c.app))).count();
            both as f64 / (core.len() + list.len() - both).max(1) as f64
        };
        let best = self
            .setups
            .iter()
            .enumerate()
            .filter(|(_, s)| s.display == display)
            .map(|(i, s)| (i, alike(s)))
            .filter(|(_, k)| *k >= 0.6)
            .max_by(|a, b| a.1.total_cmp(&b.1));
        let i = match best {
            Some((i, _)) => i,
            None => {
                let id = self.setups.iter().map(|s| s.id).max().unwrap_or(0) + 1;
                self.setups.push(Setup { id, display: display.into(), label: label.into(), ..Default::default() });
                self.setups.len() - 1
            }
        };
        let s = &mut self.setups[i];
        let before = s.clone();
        s.label = label.to_string();
        s.days.retain(|d| *d < day);
        s.days.push(day);
        if s.days.len() > SETUP_KEEP {
            s.days.drain(..s.days.len() - SETUP_KEEP);
        }
        for w in list {
            let win = SavedWin { title: String::new(), ..w.clone() };
            match s.members.iter_mut().find(|m| same(&m.win.app, &win.app)) {
                Some(m) => {
                    m.win = win;
                    if m.days.last() != Some(&day) {
                        m.days.push(day);
                    }
                }
                None => s.members.push(Member { win, days: vec![day] }),
            }
        }
        let days = s.days.clone();
        for m in &mut s.members {
            m.days.retain(|d| days.contains(d));
        }
        s.members.retain(|m| !m.days.is_empty());
        *s != before
    }

    /// What wasn't used for FORGET_DAYS goes, and the longest unused past
    /// the bounds. Whether anything went.
    pub fn prune(&mut self, day: i64) -> bool {
        let had = (self.apps.len(), self.setups.len());
        self.apps.retain(|a| a.last_day() > day - FORGET_DAYS);
        self.setups.retain(|s| s.days.last().is_some_and(|d| *d > day - FORGET_DAYS));
        while self.apps.len() > APPS {
            let Some(i) = self.apps.iter().enumerate().min_by_key(|(_, a)| (a.last_day(), a.visits.len())).map(|(i, _)| i) else { break };
            self.apps.remove(i);
        }
        while self.setups.len() > SETUPS {
            let Some(i) = self.setups.iter().enumerate().min_by_key(|(_, s)| (s.days.last().copied(), s.days.len())).map(|(i, _)| i) else { break };
            self.setups.remove(i);
        }
        had != (self.apps.len(), self.setups.len())
    }

    pub fn forget_app(&mut self, app: &str) {
        self.apps.retain(|a| !same(&a.app, app));
    }
    pub fn forget_setup(&mut self, id: u64) {
        self.setups.retain(|s| s.id != id);
    }

    // ── what was learned ──

    /// Where an app usually is with these displays connected: at least
    /// CLEAR_DAYS days of use, all but one of the last VISITS alike. None
    /// while it isn't clear.
    pub fn usual(&self, app: &str, screens: &[String]) -> Option<Usual> {
        self.apps.iter().find(|a| same(&a.app, app) && a.screens == screens)?.usual()
    }

    /// The setups to offer today
    pub fn offered(&self, day: i64) -> Vec<&Setup> {
        let mut l = self.usual_setups(day);
        l.truncate(OFFER);
        l
    }

    /// The setups that are clear, most used first: seen on SETUP_DAYS days
    /// lately, 2 apps or more, none that is only a part of another
    pub fn usual_setups(&self, day: i64) -> Vec<&Setup> {
        let mut list: Vec<&Setup> = self.setups.iter().filter(|s| s.recent(day) >= SETUP_DAYS && s.core().len() >= 2).collect();
        list.sort_by_key(|s| (std::cmp::Reverse(s.recent(day)), std::cmp::Reverse(s.days.last().copied()), s.id));
        let mut out: Vec<&Setup> = Vec::new();
        for s in list {
            let apps = s.apps();
            let part = out.iter().any(|o| {
                let theirs = o.apps();
                o.display == s.display && (apps.iter().all(|a| theirs.contains(a)) || theirs.iter().all(|a| apps.contains(a)))
            });
            if !part {
                out.push(s);
            }
        }
        out
    }
}

impl AppRec {
    fn last_day(&self) -> i64 {
        self.visits.last().map_or(i64::MIN, |v| v.day)
    }
    pub fn usual(&self) -> Option<Usual> {
        let n = self.visits.len();
        if n < CLEAR_DAYS {
            return None;
        }
        let need = CLEAR_DAYS.max(n - 1);
        let display = most(self.visits.iter().map(|v| v.place.display.clone()), need)?;
        let on: Vec<&Place> = self.visits.iter().map(|v| &v.place).filter(|p| p.display == display).collect();
        let mut count: BTreeMap<&String, usize> = BTreeMap::new();
        for a in on.iter().flat_map(|p| p.with.iter()) {
            *count.entry(a).or_insert(0) += 1;
        }
        let with: Vec<String> = count.into_iter().filter(|(_, k)| *k >= need).map(|(a, _)| a.clone()).collect();
        let alone = on.iter().filter(|p| p.with.is_empty()).count() >= need;
        let floating = most(on.iter().map(|p| p.floating), need);
        // (its place: the newest day's that enough days are near)
        let like: Vec<&Place> = on.iter().filter(|p| floating == Some(p.floating)).copied().collect();
        let spot = like.iter().rev().find(|p| like.iter().filter(|q| near(p.rect, q.rect)).count() >= need);
        Some(Usual {
            label: on.last().map(|p| p.label.clone()).unwrap_or_default(),
            display,
            with,
            alone,
            floating,
            rect: spot.map(|p| p.rect),
            tile: spot.map(|p| p.tile.clone()).unwrap_or_default(),
        })
    }
}

/// The value at least `need` of them have
fn most<T: PartialEq + Clone>(all: impl Iterator<Item = T>, need: usize) -> Option<T> {
    let v: Vec<T> = all.collect();
    v.iter().find(|x| v.iter().filter(|y| y == x).count() >= need).cloned()
}

impl Setup {
    /// The days it was seen lately
    fn recent(&self, day: i64) -> usize {
        self.days.iter().filter(|d| **d > day - SETUP_RECENT).count()
    }
    /// The apps that make it (there on at least 3 of 5 of its days), left to right
    pub fn core(&self) -> Vec<&SavedWin> {
        let mut l: Vec<&SavedWin> = self.members.iter().filter(|m| m.days.len() * 5 >= self.days.len() * 3).map(|m| &m.win).collect();
        l.sort_by(|a, b| (a.rect[0], a.rect[1]).partial_cmp(&(b.rect[0], b.rect[1])).unwrap_or(std::cmp::Ordering::Equal));
        l
    }
    pub fn apps(&self) -> Vec<String> {
        self.core().into_iter().map(|w| w.app.clone()).collect()
    }
    /// As a saved layout, to bring it back or keep it
    pub fn layout(&self, name: &str, now: i64) -> Layout {
        Layout { name: name.into(), saved: now, windows: self.core().into_iter().cloned().collect(), display_key: self.display.clone(), ..Default::default() }
    }
}

// ── watching ────────────────────────────────────────────────────────────────

/// Which apps are on a space (by its display, never its number) since when
#[derive(Default)]
pub struct Watcher {
    rests: HashMap<String, i64>,
}

impl Watcher {
    /// The spaces now: the ones whose apps have stayed the same for REST_MS
    /// are learned. (whether anything was, ms until the next one is due)
    pub fn look(&mut self, learned: &mut Learned, screens: &[String], spaces: &[Space], now: i64) -> (bool, Option<i64>) {
        let day = day_of(now);
        let mut changed = false;
        let mut next: Option<i64> = None;
        let mut keep: HashMap<String, i64> = HashMap::new();
        for s in spaces {
            let apps = s.apps();
            if apps.is_empty() {
                continue;
            }
            let k = format!("{}\t{}\t{}", screens.join("\n"), s.display, apps.join("\n"));
            let since = self.rests.get(&k).copied().filter(|t| *t <= now).unwrap_or(now);
            keep.insert(k, since);
            let left = since + REST_MS - now;
            if left > 0 {
                next = Some(next.map_or(left, |n| n.min(left)));
                continue;
            }
            for w in mains(&s.wins) {
                // (windows on several spaces: it has no one place)
                if spaces.iter().any(|o| o.id != s.id && o.wins.iter().any(|x| same(&x.app, &w.app))) {
                    continue;
                }
                let with = apps.iter().filter(|a| !same(a, &w.app) && !generic(a)).cloned().collect();
                changed |= learned.note_app(&w.app, screens, Place { display: s.display.clone(), label: s.label.clone(), with, floating: w.floating, rect: w.rect, tile: w.tile.clone() }, day);
            }
            changed |= learned.note_setup(&s.display, &s.label, &s.wins, day);
        }
        self.rests = keep;
        if changed {
            learned.prune(day);
        }
        (changed, next)
    }
    pub fn clear(&mut self) {
        self.rests.clear();
    }
}

// ── placing ─────────────────────────────────────────────────────────────────

/// Where an app that just opened goes
#[derive(Clone, Debug, PartialEq)]
pub enum Go {
    Stay,
    To(i32),
    /// a new space after the last of the display with this identity
    New(String),
}

/// The space `u` means now. `here`: the space the window opened on;
/// `spaces`: every space, without that window. The one with most of its
/// usual companions; for an app with a space of its own, an empty one. With
/// none of its companions open there's nothing to go to: it stays, unless
/// its display is another.
pub fn resolve(u: &Usual, here: i32, spaces: &[Space], connected: &[String]) -> Go {
    if !connected.contains(&u.display) {
        return Go::Stay;
    }
    let mine: Vec<&Space> = spaces.iter().filter(|s| s.display == u.display).collect();
    let on_display = mine.iter().any(|s| s.id == here);
    if !u.with.is_empty() {
        // (as many on two spaces: the one you're on, the one shown, the first)
        let best = mine.iter().max_by_key(|s| (s.has_of(&u.with), s.id == here, s.shown, std::cmp::Reverse(s.id)));
        if let Some(b) = best.filter(|b| b.has_of(&u.with) * 2 >= u.with.len()) {
            return if b.id == here { Go::Stay } else { Go::To(b.id) };
        }
    }
    if on_display && !u.alone {
        return Go::Stay;
    }
    if mine.iter().any(|s| s.id == here && s.wins.is_empty()) {
        return Go::Stay;
    }
    match mine.iter().filter(|s| s.wins.is_empty()).max_by_key(|s| (s.shown, std::cmp::Reverse(s.id))) {
        Some(s) => Go::To(s.id),
        None => Go::New(u.display.clone()),
    }
}

/// A window that just opened, for `may_place`
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Opened {
    /// the user's own window rule is for this app
    pub rule: bool,
    /// "Don't place this app"
    pub never: bool,
    /// a restored layout, a reopened window or an automation is putting it
    pub awaited: bool,
    /// a dialog, a picker, the shell's own (by class and title)
    pub dialog: bool,
    /// the app had a window already (its splash doesn't count)
    pub had: bool,
    /// it opened on a space on screen (else something sent it elsewhere)
    pub in_view: bool,
    /// pinned, full screen or in a tab group
    pub special: bool,
    pub floating: bool,
    /// new windows float (windowRules.defaultLayout)
    pub floats: bool,
    /// its place as it opened, fractions
    pub rect: [f64; 4],
}

/// A small window for the place it should take, or one that floats by
/// itself where windows are tiled: a splash, a dialog, a window with a
/// parent (Hyprland doesn't say which). The app's own window comes after it.
pub fn passing(floating: bool, floats: bool, rect: [f64; 4], want_floating: Option<bool>, want: Option<[f64; 4]>) -> bool {
    if floating && !floats && want_floating != Some(true) {
        return true;
    }
    floating && want.is_some_and(|w| rect[2] < w[2] * 0.6 && rect[3] < w[3] * 0.6)
}

pub fn may_place(o: &Opened, u: &Usual) -> bool {
    !(o.rule || o.never || o.awaited || o.dialog || o.had || !o.in_view || o.special) && !passing(o.floating, o.floats, o.rect, u.floating, u.rect)
}

/// Whether all these apps share one of the spaces: (space, app) for each window
pub fn together(apps: &[String], wins: &[(i32, String)]) -> bool {
    let ids: BTreeSet<i32> = wins.iter().map(|w| w.0).collect();
    !apps.is_empty() && ids.into_iter().any(|id| apps.iter().all(|a| wins.iter().any(|(w, x)| *w == id && same(x, a))))
}

// ── the file ────────────────────────────────────────────────────────────────

pub fn path() -> PathBuf {
    crate::util::state_dir().join("learned-setups.json")
}
/// The pairs of apps counted until 24 Dec: they say nothing of places
pub fn old_path() -> PathBuf {
    crate::util::state_dir().join("layout-learning.json")
}
pub fn parse(text: &str) -> Learned {
    serde_json::from_str(text).unwrap_or_default()
}
pub fn text(l: &Learned) -> String {
    serde_json::to_string(&Learned { version: 1, ..l.clone() }).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    const DAY: i64 = 86_400_000;
    /// (noon, a while after 1970, whatever the time zone)
    const T0: i64 = 1000 * DAY + DAY / 2;
    const LEFT: [f64; 4] = [0.0, 0.0, 0.5, 1.0];
    const RIGHT: [f64; 4] = [0.5, 0.0, 0.5, 1.0];

    fn v(l: &[&str]) -> Vec<String> {
        l.iter().map(|x| x.to_string()).collect()
    }
    fn win(app: &str, rect: [f64; 4], floating: bool) -> SavedWin {
        SavedWin { app: app.into(), class: app.into(), title: "private".into(), floating, rect, ..Default::default() }
    }
    fn space(id: i32, display: &str, apps: &[&str]) -> Space {
        let n = apps.len().max(1) as f64;
        let wins = apps.iter().enumerate().map(|(i, a)| win(a, [i as f64 / n, 0.0, 1.0 / n, 1.0], false)).collect();
        Space { id, display: display.into(), label: display.into(), shown: false, wins }
    }
    /// These spaces, left alone for a while on day `d`
    fn day(w: &mut Watcher, l: &mut Learned, d: i64, screens: &[&str], spaces: &[Space]) {
        w.look(l, &v(screens), spaces, T0 + d * DAY);
        w.look(l, &v(screens), spaces, T0 + d * DAY + REST_MS);
    }

    #[test]
    fn one_evening_is_no_habit() {
        let (mut w, mut l) = (Watcher::default(), Learned::default());
        let s = [space(1, "P", &["code", "foot"]), space(2, "P", &["mail"])];
        // twenty times in one day
        for i in 0..20 {
            w.look(&mut l, &v(&["P"]), &s, T0 + i * REST_MS / 2);
        }
        assert!(l.usual("code", &v(&["P"])).is_none());
        assert_eq!(l.apps.iter().map(|a| a.visits.len()).collect::<Vec<_>>(), vec![1, 1, 1]);
        assert!(l.offered(day_of(T0)).is_empty());
        day(&mut w, &mut l, 1, &["P"], &s);
        assert!(l.usual("code", &v(&["P"])).is_none());
        day(&mut w, &mut l, 2, &["P"], &s);
        let u = l.usual("Code", &v(&["P"])).unwrap();
        assert_eq!((u.with, u.alone, u.floating), (v(&["foot"]), false, Some(false)));
        assert!(l.usual("mail", &v(&["P"])).unwrap().alone);
        assert_eq!(l.offered(day_of(T0 + 2 * DAY)).len(), 1);
    }

    #[test]
    fn an_evening_past_midnight_is_one_day() {
        // (04:00 starts the day, in local time)
        let four = (0..DAY / 900_000).map(|q| T0 + q * 900_000).find(|t| day_of(*t) != day_of(*t - 1)).unwrap();
        assert_eq!(day_of(four), day_of(four + 20 * 3_600_000));
        assert_ne!(day_of(four - 1), day_of(four));
    }

    #[test]
    fn a_space_counts_only_once_it_rests() {
        let (mut w, mut l) = (Watcher::default(), Learned::default());
        let s = [space(1, "P", &["code"])];
        assert_eq!(w.look(&mut l, &v(&["P"]), &s, T0), (false, Some(REST_MS)));
        assert_eq!(w.look(&mut l, &v(&["P"]), &s, T0 + 60_000), (false, Some(REST_MS - 60_000)));
        // another app joined: it starts again
        let s2 = [space(1, "P", &["code", "foot"])];
        assert_eq!(w.look(&mut l, &v(&["P"]), &s2, T0 + REST_MS), (false, Some(REST_MS)));
        assert_eq!(w.look(&mut l, &v(&["P"]), &s2, T0 + 2 * REST_MS), (true, None));
        // nothing new: nothing to write, nothing to wait for
        assert_eq!(w.look(&mut l, &v(&["P"]), &s2, T0 + 3 * REST_MS), (false, None));
    }

    #[test]
    fn renumbering_changes_nothing() {
        let (mut w, mut l) = (Watcher::default(), Learned::default());
        // the same space is 3, then 2 (one before it closed), within one rest
        w.look(&mut l, &v(&["P"]), &[space(1, "P", &["a"]), space(2, "P", &["b"]), space(3, "P", &["code", "foot"])], T0);
        let (c, _) = w.look(&mut l, &v(&["P"]), &[space(1, "P", &["a"]), space(2, "P", &["code", "foot"])], T0 + REST_MS);
        assert!(c);
        // a different number each day is still one place, found by what's on it
        day(&mut w, &mut l, 1, &["P"], &[space(5, "P", &["code", "foot"])]);
        day(&mut w, &mut l, 2, &["P"], &[space(1, "P", &["code", "foot"])]);
        let u = l.usual("code", &v(&["P"])).unwrap();
        let now = [space(1, "P", &["web"]), space(4, "P", &["foot"])];
        assert_eq!(resolve(&u, 1, &now, &v(&["P"])), Go::To(4));
        assert_eq!(l.setups.len(), 1, "code and foot; a and b were alone");
    }

    #[test]
    fn moving_it_teaches_the_new_place() {
        let (mut w, mut l) = (Watcher::default(), Learned::default());
        for d in 0..5 {
            day(&mut w, &mut l, d, &["P"], &[space(1, "P", &["chat", "mail"]), space(2, "P", &["code"])]);
        }
        let with = |l: &Learned| l.usual("chat", &v(&["P"])).map(|u| u.with);
        assert_eq!(with(&l), Some(v(&["mail"])));
        // moved beside Code by hand: once changes nothing, twice and it's
        // left where it opens, and in time the new place is the usual one
        let moved = [space(1, "P", &["mail"]), space(2, "P", &["code", "chat"])];
        day(&mut w, &mut l, 5, &["P"], &moved);
        assert_eq!(with(&l), Some(v(&["mail"])));
        day(&mut w, &mut l, 6, &["P"], &moved);
        assert_eq!(with(&l), Some(vec![]), "still that display, no space");
        for d in 7..9 {
            day(&mut w, &mut l, d, &["P"], &moved);
        }
        assert_eq!(with(&l), Some(v(&["code"])));
        // later the same day counts, not the first place of the day
        let (mut w, mut l) = (Watcher::default(), Learned::default());
        w.look(&mut l, &v(&["P"]), &moved, T0);
        w.look(&mut l, &v(&["P"]), &moved, T0 + REST_MS);
        let back = [space(1, "P", &["mail", "chat"]), space(2, "P", &["code"])];
        w.look(&mut l, &v(&["P"]), &back, T0 + 2 * REST_MS);
        w.look(&mut l, &v(&["P"]), &back, T0 + 3 * REST_MS);
        let chat = l.apps.iter().find(|a| a.app == "chat").unwrap();
        assert_eq!((chat.visits.len(), chat.visits[0].place.with.clone()), (1, v(&["mail"])));
    }

    #[test]
    fn docked_and_undocked_are_learned_apart() {
        let (mut w, mut l) = (Watcher::default(), Learned::default());
        for d in 0..3 {
            day(&mut w, &mut l, d, &["D", "P"], &[space(101, "D", &["code", "web"])]);
            let evening = [space(1, "P", &["code"])];
            w.look(&mut l, &v(&["P"]), &evening, T0 + d * DAY + 2 * REST_MS);
            w.look(&mut l, &v(&["P"]), &evening, T0 + d * DAY + 3 * REST_MS);
        }
        assert_eq!(l.usual("code", &v(&["D", "P"])).unwrap().display, "D");
        assert!(l.usual("code", &v(&["P"])).unwrap().alone);
        assert!(l.usual("code", &v(&["X"])).is_none());
    }

    #[test]
    fn an_app_on_two_spaces_has_no_place() {
        let (mut w, mut l) = (Watcher::default(), Learned::default());
        for d in 0..4 {
            day(&mut w, &mut l, d, &["P"], &[space(1, "P", &["web", "code"]), space(2, "P", &["web", "mail"])]);
        }
        assert!(l.usual("web", &v(&["P"])).is_none());
        assert_eq!(l.usual("mail", &v(&["P"])).unwrap().with, v(&["web"]));
        // names many programs share aren't learned either
        assert!(generic("electron") && generic("electron34") && generic("Java") && !generic("electronmail"));
        assert!(!l.note_app("electron", &[], Place::default(), 1));
    }

    #[test]
    fn the_place_is_kept_when_it_is_one() {
        let mut l = Learned::default();
        let at = |rect, floating, tile: &str| Place { display: "P".into(), floating, rect, tile: tile.into(), ..Default::default() };
        for (d, x) in [(1, 0.70), (2, 0.72), (3, 0.71)] {
            l.note_app("calc", &[], at([x, 0.1, 0.2, 0.4], true, ""), d);
        }
        let u = l.usual("calc", &[]).unwrap();
        assert_eq!((u.floating, u.rect), (Some(true), Some([0.71, 0.1, 0.2, 0.4])));
        // all over the screen: floating, but no place
        for (d, x) in [(1, 0.0), (2, 0.3), (3, 0.7)] {
            l.note_app("notes", &[], at([x, 0.1, 0.2, 0.4], true, ""), d);
        }
        let u = l.usual("notes", &[]).unwrap();
        assert_eq!((u.floating, u.rect), (Some(true), None));
        for d in 1..4 {
            l.note_app("web", &[], at(LEFT, false, "left"), d);
        }
        assert_eq!(l.usual("web", &[]).unwrap().tile, "left");
    }

    #[test]
    fn where_it_goes() {
        let u = Usual { display: "P".into(), with: v(&["foot", "web"]), ..Default::default() };
        let p = v(&["P"]);
        // already with them, or as many there as here: it stays
        assert_eq!(resolve(&u, 1, &[space(1, "P", &["foot", "web"]), space(2, "P", &["mail"])], &p), Go::Stay);
        assert_eq!(resolve(&u, 1, &[space(1, "P", &["foot"]), space(2, "P", &["web"])], &p), Go::Stay);
        assert_eq!(resolve(&u, 1, &[space(1, "P", &["foot"]), space(2, "P", &["web", "foot"])], &p), Go::To(2));
        // none of them open: nothing to go to
        assert_eq!(resolve(&u, 1, &[space(1, "P", &["mail"])], &p), Go::Stay);
        // its display isn't connected
        assert_eq!(resolve(&u, 1, &[space(1, "X", &["foot", "web"])], &v(&["X"])), Go::Stay);
        // its display is another: there, an empty space first
        let mut shown = space(101, "P", &[]);
        shown.shown = true;
        assert_eq!(resolve(&u, 1, &[space(1, "X", &[]), shown, space(102, "P", &["mail"])], &v(&["P", "X"])), Go::To(101));
        assert_eq!(resolve(&u, 1, &[space(1, "X", &[]), space(101, "P", &["mail"])], &v(&["P", "X"])), Go::New("P".into()));
        // a space of its own
        let a = Usual { display: "P".into(), alone: true, ..Default::default() };
        assert_eq!(resolve(&a, 1, &[space(1, "P", &[]), space(2, "P", &["mail"])], &p), Go::Stay);
        assert_eq!(resolve(&a, 1, &[space(1, "P", &["code"]), space(2, "P", &["mail"])], &p), Go::New("P".into()));
        // only the display is clear
        let d = Usual { display: "P".into(), ..Default::default() };
        assert_eq!(resolve(&d, 1, &[space(1, "P", &["code"])], &p), Go::Stay);
    }

    #[test]
    fn what_is_never_placed() {
        let u = Usual { floating: Some(false), ..Default::default() };
        let ok = Opened { in_view: true, rect: LEFT, ..Default::default() };
        assert!(may_place(&ok, &u));
        for o in [
            Opened { rule: true, ..ok.clone() },
            Opened { never: true, ..ok.clone() },
            Opened { awaited: true, ..ok.clone() },
            Opened { dialog: true, ..ok.clone() },
            Opened { had: true, ..ok.clone() },
            Opened { in_view: false, ..ok.clone() },
            Opened { special: true, ..ok.clone() },
            // floats by itself among tiled windows: a dialog or a splash
            Opened { floating: true, ..ok.clone() },
        ] {
            assert!(!may_place(&o, &u), "{o:?}");
        }
        // where every window floats, that says nothing; a much smaller one is a splash
        let free = Opened { floating: true, floats: true, ..ok.clone() };
        assert!(may_place(&free, &u));
        let f = Usual { floating: Some(true), rect: Some([0.1, 0.1, 0.8, 0.8]), ..Default::default() };
        assert!(may_place(&free, &f));
        assert!(!may_place(&Opened { rect: [0.4, 0.4, 0.2, 0.2], ..free.clone() }, &f));
        // an app that always floats (a calculator) is no dialog
        let calc = Usual { floating: Some(true), rect: Some([0.7, 0.1, 0.2, 0.4]), ..Default::default() };
        assert!(may_place(&Opened { floating: true, rect: [0.4, 0.3, 0.2, 0.4], ..ok }, &calc));
    }

    #[test]
    fn setups_are_offered_after_days_and_lose_the_odd_guest() {
        let (mut w, mut l) = (Watcher::default(), Learned::default());
        for d in 0..4 {
            let mut apps = vec!["code", "web", "foot"];
            if d == 1 {
                apps.push("mail");
            }
            day(&mut w, &mut l, d, &["P"], &[space(1 + d as i32, "P", &apps)]);
        }
        let today = day_of(T0 + 3 * DAY);
        let o = l.offered(today);
        assert_eq!(o.len(), 1);
        assert_eq!(o[0].apps(), v(&["code", "web", "foot"]));
        let lay = o[0].layout("Work", 7);
        assert_eq!((lay.name.as_str(), lay.display_key.as_str(), lay.windows.len()), ("Work", "P", 3));
        assert!(lay.windows.iter().all(|w| w.title.is_empty()), "no titles are kept");
        assert!(!text(&l).contains("private"));
        // not seen for a month: no longer offered
        assert!(l.offered(today + 40).is_empty());
        // already open together on a space
        let wins = |l: &[(i32, &str)]| l.iter().map(|(i, a)| (*i, a.to_string())).collect::<Vec<_>>();
        let apps = v(&["code", "web"]);
        assert!(together(&apps, &wins(&[(2, "Code"), (2, "web"), (1, "mail")])));
        assert!(!together(&apps, &wins(&[(2, "code"), (1, "web")])));
    }

    #[test]
    fn a_part_of_a_setup_is_not_offered_beside_it() {
        let mut l = Learned::default();
        let four: Vec<SavedWin> = ["a", "b", "c", "d"].iter().map(|a| win(a, LEFT, false)).collect();
        for d in 1..6 {
            l.note_setup("P", "P", &four, d);
        }
        for d in 1..4 {
            l.note_setup("P", "P", &four[..2], d);
        }
        assert_eq!(l.setups.len(), 2);
        assert_eq!(l.offered(6).len(), 1);
        // too many apps, or one: no setup
        let many: Vec<SavedWin> = (0..7).map(|i| win(&format!("m{i}"), RIGHT, false)).collect();
        assert!(!l.note_setup("P", "P", &many, 6));
        assert!(!l.note_setup("P", "P", &[win("a", LEFT, false), win("a", RIGHT, false)], 6));
    }

    #[test]
    fn it_stays_small_and_forgets() {
        let mut l = Learned::default();
        for i in 0..200 {
            l.note_app(&format!("app{i}"), &[], Place::default(), 100 + i);
            l.note_setup("P", "P", &[win(&format!("x{i}"), LEFT, false), win(&format!("y{i}"), RIGHT, false)], 100 + i);
        }
        assert!(l.prune(299));
        assert!(l.apps.len() <= APPS && l.setups.len() == SETUPS);
        assert!(l.apps.iter().all(|a| a.visits[0].day > 299 - FORGET_DAYS));
        assert!(l.apps.iter().any(|a| a.app == "app199"));
        l.prune(299 + FORGET_DAYS);
        assert!(l.apps.is_empty() && l.setups.is_empty());
        // one of each, by hand
        l.note_app("a", &[], Place::default(), 1);
        l.note_app("a", &v(&["D"]), Place::default(), 1);
        l.note_setup("P", "P", &[win("a", LEFT, false), win("b", RIGHT, false)], 1);
        l.forget_app("A");
        l.forget_setup(1);
        assert_eq!((l.apps.len(), l.setups.len()), (0, 0));
    }

    #[test]
    fn the_file_round_trips() {
        let mut l = Learned { version: 1, ..Default::default() };
        l.note_app("code", &v(&["P"]), Place { with: v(&["web"]), ..Default::default() }, 5);
        l.note_setup("P", "Built-in", &[win("a", LEFT, false), win("b", RIGHT, true)], 5);
        assert_eq!(parse(&text(&l)), l);
        assert_eq!(parse("not json"), Learned::default());
        // (the older file's pairs are nothing here)
        assert_eq!(parse(r#"{"pairs":{"a\tb":4}}"#), Learned::default());
    }
}
