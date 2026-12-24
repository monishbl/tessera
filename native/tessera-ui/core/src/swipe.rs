//! Motion that follows the finger (24 Dec): cards swiped away, panels pulled
//! down from the menu bar and pushed back up. While the finger is down the
//! thing is where the finger has it; let go, it goes on at the finger's
//! speed, off or back to its place.
//!
//! The maths here is pure and tested: the finger's speed, the pull the wrong
//! way, what letting go means, the spring, and which movements are a swipe
//! at all (a click, a scroll and a wheel never are). core/ui/swipe.slint
//! draws with it (`swipe_global!`); `watch` finds pulls among a window's
//! pointer events (the mouse, and a finger on the screen: touch.rs), and
//! `Events` reads the touchpad's from Hyprland (hypr/tessera/gestures.lua).

use crate::wayland::Surface;
use crate::Msg;
use slint::platform::{PointerEventButton, WindowEvent};
use smithay_client_toolkit::reexports::calloop::channel::Sender;
use std::cell::RefCell;
use std::collections::VecDeque;
use std::rc::Rc;
use std::time::Instant;

/// The speed at letting go is the last moments' (ms), not the last event's:
/// one late or doubled event said anything
const SPEED_OVER: f64 = 90.0;
/// Still for this long (ms) before letting go: no speed left
const RESTED: f64 = 60.0;
/// A fling: px per ms its way (as the cards' swipe always had)
pub const FLING: f32 = 0.9;
/// Moving back faster than this (px per ms) at letting go: it stays
const BACK: f32 = 0.3;
/// How far a panel is pulled from closed to open (px)
pub const PANEL_PX: f32 = 220.0;
/// Where a pull would be after this long (ms) at its speed decides whether
/// it opens: far enough, or fast enough
const AHEAD: f32 = 150.0;
/// A press that moves this far (px) up or down is a pull, not a click
const SLOP: f32 = 10.0;
/// The menu bar's height
const BAR: f32 = 30.0;

/// Milliseconds since the first call (the speed's clock)
pub fn now() -> f64 {
    static START: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
    START.get_or_init(Instant::now).elapsed().as_secs_f64() * 1000.0
}

/// Where a finger has been in its last moments, for its speed
#[derive(Clone, Debug, Default)]
pub struct Track(VecDeque<(f64, f32)>);

impl Track {
    pub fn push(&mut self, ms: f64, at: f32) {
        self.0.push_back((ms, at));
        while self.0.front().is_some_and(|p| ms - p.0 > SPEED_OVER) {
            self.0.pop_front();
        }
    }
    /// Its speed now, per ms (0 once it has rested)
    pub fn speed(&self, ms: f64) -> f32 {
        let (Some(a), Some(b)) = (self.0.front(), self.0.back()) else { return 0.0 };
        if ms - b.0 > RESTED || self.0.len() < 2 {
            return 0.0;
        }
        (b.1 - a.1) / (b.0 - a.0).max(8.0) as f32
    }
}

/// How far something gives when pulled `over` past where it may go: less and
/// less, never `room` (the iPhone's rubber band)
pub fn rubber(over: f32, room: f32) -> f32 {
    if over <= 0.0 || room <= 0.0 {
        return 0.0;
    }
    (1.0 - 1.0 / (over * 0.55 / room + 1.0)) * room
}

/// Where a card is drawn for a finger `raw` px to the right of where it took
/// it: under the finger; to the left it only gives, unless it may go `both` ways
pub fn drawn(raw: f32, both: bool, room: f32) -> f32 {
    if raw < 0.0 && !both { -rubber(-raw, room) } else { raw }
}

/// Let go of a card `width` wide: which way it goes (-1 left, 1 right), 0
/// back to its place. Off past a third of the way, or flung; never against
/// the finger, nor a way it may not go
pub fn let_go(raw: f32, speed: f32, width: f32, both: bool) -> i32 {
    let way = if raw > 0.0 {
        1.0
    } else if raw < 0.0 && both {
        -1.0
    } else {
        return 0;
    };
    if speed * way < -BACK {
        return 0;
    }
    if raw * way > width / 3.0 || speed * way > FLING { way as i32 } else { 0 }
}

/// How long a card takes to go off (ms): as long as its speed asks, within reason
pub fn fly_ms(distance: f32, speed: f32) -> f32 {
    (distance.abs() / speed.abs().max(0.01)).clamp(90.0, 200.0)
}

/// Where it is at `t` (0..1 of its time) after letting go at `from`, moving
/// `speed` per that whole time. `off`: away to `to`, never slower than
/// needed to be there at the end. Else a spring to `to`, which it reaches at 1
pub fn glide(t: f32, from: f32, to: f32, speed: f32, off: bool) -> f32 {
    if t >= 1.0 {
        return to;
    }
    let t = t.max(0.0);
    let d = to - from;
    if off {
        // (starts at the finger's speed, if that's its way, and never turns back)
        let v = if d >= 0.0 { speed.clamp(0.0, 2.0 * d) } else { speed.clamp(2.0 * d, 0.0) };
        return from + v * t + (d - v) * t * t;
    }
    // damping 0.86: a small overshoot, within 0.5 % of its place at the end
    const DECAY: f32 = 5.5;
    let turn = DECAY / 0.86 * (1.0f32 - 0.86 * 0.86).sqrt();
    let a = -d;
    let b = (speed + DECAY * a) / turn;
    to + (-DECAY * t).exp() * (a * (turn * t).cos() + b * (turn * t).sin())
}

// ── Panels ──────────────────────────────────────────────────────────────────

/// A panel's pull, sent to its part ("controlcenter", "notifications")
#[derive(Clone, Debug, PartialEq)]
pub enum Pull {
    /// The finger took it, on this screen: to `open` it, or to close it
    Begin { output: String, open: bool },
    /// The finger is this far (px) down from there (up: negative)
    By(f32),
    /// Let go; `cancelled`: taken away, so it goes back to how it was
    End { cancelled: bool },
}

/// How long without news of the finger before its pull counts as let go (the
/// end can be lost with the window it began on): a panel never stays
/// half open, without its keys
pub const LOST: std::time::Duration = std::time::Duration::from_secs(3);

/// A panel in the finger's hold: how open it is, and what letting go means
#[derive(Clone, Debug)]
pub struct Held {
    base: f32,
    raw: f32,
    track: Track,
}

impl Held {
    /// (`open`: it was, and is being pushed back up)
    pub fn new(open: bool, ms: f64) -> Self {
        let base = if open { 1.0 } else { 0.0 };
        let mut track = Track::default();
        track.push(ms, base);
        Self { base, raw: base, track }
    }
    /// It was open when the finger took it
    pub fn was_open(&self) -> bool {
        self.base > 0.5
    }
    pub fn to(&mut self, px: f32, ms: f64) -> f32 {
        self.raw = self.base + px / PANEL_PX;
        self.track.push(ms, self.raw);
        self.shown()
    }
    /// How open it's drawn: 0 closed, 1 open, a little past it further down
    pub fn shown(&self) -> f32 {
        if self.raw > 1.0 { 1.0 + rubber(self.raw - 1.0, 0.12) } else { self.raw.max(0.0) }
    }
    /// Let go: whether it ends open, and its speed (openness per ms)
    pub fn end(&self, cancelled: bool, ms: f64) -> (bool, f32) {
        if cancelled {
            return (self.was_open(), 0.0);
        }
        let speed = self.track.speed(ms);
        (self.raw + speed * AHEAD > 0.5, speed.clamp(-0.02, 0.02))
    }
}

/// Which panel a pull down from the menu bar at `x` brings (its part's name):
/// on the clock and past it Notification Center, on the rest of the right
/// side Control Center; None on the left (the menus, the spaces) and in the
/// middle (the island)
pub fn bar_panel(x: f32, width: f32, clock: Option<f32>) -> Option<&'static str> {
    if x < width / 2.0 + 220.0 || x > width {
        return None;
    }
    Some(if clock.is_some_and(|c| x >= c - 6.0) { "notifications" } else { "controlcenter" })
}

/// What a window's pointer events make of a press that moves
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Drag {
    #[default]
    Idle,
    /// pressed here, not a pull yet
    Pressed(f32, f32),
    /// a pull, from this height
    Pulling(f32),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Step {
    /// the window's own
    Pass,
    /// a pull begins at this press, down or up: may it?
    Ask { at: (f32, f32), down: bool },
    By(f32),
    End { cancelled: bool },
}

impl Drag {
    pub fn press(&mut self, x: f32, y: f32, left: bool) -> Step {
        if let Drag::Pulling(_) = self {
            // (another button, or a second press: the pull ends as it is)
            *self = Drag::Idle;
            return Step::End { cancelled: true };
        }
        *self = if left { Drag::Pressed(x, y) } else { Drag::Idle };
        Step::Pass
    }
    pub fn moved(&mut self, x: f32, y: f32) -> Step {
        match *self {
            Drag::Idle => Step::Pass,
            Drag::Pulling(from) => Step::By(y - from),
            Drag::Pressed(x0, y0) => {
                let (dx, dy) = (x - x0, y - y0);
                if dx.abs().max(dy.abs()) < SLOP {
                    return Step::Pass;
                }
                *self = Drag::Idle;
                // (sideways or slanting: a drag of the window's own)
                if dy.abs() < 1.5 * dx.abs() { Step::Pass } else { Step::Ask { at: (x0, y0), down: dy > 0.0 } }
            }
        }
    }
    /// The answer to Ask was yes (the pull counts from here, so nothing jumps)
    pub fn pull(&mut self, y: f32) {
        *self = Drag::Pulling(y);
    }
    pub fn up(&mut self, gone: bool) -> Step {
        match std::mem::take(self) {
            Drag::Pulling(_) => Step::End { cancelled: gone },
            _ => Step::Pass,
        }
    }
}

/// What `Surface::dispatch` does with an event a pull was offered
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Taken {
    /// the window's
    No,
    /// the pull's
    Yes,
    /// the pull's from now on: the window's press is taken back, so nothing is clicked
    Now,
}

/// Offer a window's pointer events to a pull. `may(where pressed, down)`
/// says which part the pull is for and how it begins; None: not a pull there
pub fn watch(s: &Surface, tx: Sender<Msg>, may: impl Fn((f32, f32), bool) -> Option<(&'static str, Pull)> + 'static) {
    let state: RefCell<(Drag, &'static str)> = RefCell::new((Drag::Idle, ""));
    *s.pull.borrow_mut() = Some(Box::new(move |e: &WindowEvent| {
        let mut st = state.borrow_mut();
        let (step, y) = match e {
            WindowEvent::PointerPressed { position, button } => (st.0.press(position.x, position.y, *button == PointerEventButton::Left), position.y),
            WindowEvent::PointerMoved { position } => (st.0.moved(position.x, position.y), position.y),
            WindowEvent::PointerReleased { .. } => (st.0.up(false), 0.0),
            WindowEvent::PointerExited => (st.0.up(true), 0.0),
            _ => return Taken::No,
        };
        let send = |part: &'static str, p: Pull| {
            let _ = tx.send(Msg::Part(part, Box::new(p)));
        };
        match step {
            Step::Pass => Taken::No,
            Step::Ask { at, down } => {
                let Some((part, begin)) = may(at, down) else { return Taken::No };
                st.0.pull(y);
                st.1 = part;
                send(part, begin);
                Taken::Now
            }
            Step::By(px) => {
                send(st.1, Pull::By(px));
                Taken::Yes
            }
            Step::End { cancelled } => {
                send(st.1, Pull::End { cancelled });
                Taken::Yes
            }
        }
    }));
}

/// A swipe up anywhere empty on an open panel's window (`empty`: the press is
/// on no control) pushes it back up
pub fn watch_up(s: &Surface, tx: Sender<Msg>, part: &'static str, empty: impl Fn() -> bool + 'static) {
    let output = s.output.clone();
    watch(s, tx, move |_, down| (!down && empty()).then(|| (part, Pull::Begin { output: output.clone(), open: false })));
}

/// A pull down from the bar brings the panel over that end of it (`clock`:
/// the clock's left edge, once it's laid out)
pub fn watch_bar(s: &Rc<Surface>, tx: Sender<Msg>, clock: impl Fn() -> Option<f32> + 'static) {
    let me = Rc::downgrade(s);
    watch(s, tx, move |(x, y), down| {
        let s = me.upgrade()?;
        if !down || y > BAR {
            return None;
        }
        Some((bar_panel(x, s.logical_size().0 as f32, clock())?, Pull::Begin { output: s.output.clone(), open: true }))
    });
}

// ── The touchpad ────────────────────────────────────────────────────────────

/// A touchpad pull as Hyprland's event socket says it (gestures.lua sends
/// `custom>>tessera:pull …`): one line to one part's message
#[derive(Debug, Default)]
pub struct Events {
    part: Option<&'static str>,
}

/// The clock's left edge on each screen, for the touchpad's pulls (the bar
/// says it as it lays it out)
pub const CLOCK: &str = "clock";

impl Events {
    pub fn feed(&mut self, line: &str) -> Option<(&'static str, Pull)> {
        self.read(line, |output| crate::surfaces::anchors::recall(output, CLOCK))
    }

    fn read(&mut self, line: &str, clock: impl Fn(&str) -> Option<f32>) -> Option<(&'static str, Pull)> {
        let rest = line.trim_end().strip_prefix("custom>>tessera:pull ")?;
        let mut w = rest.split(' ');
        match w.next()? {
            // begin <controlCenter|notificationCenter|bar> <open|close> <x> <the screen's width> <the screen>
            "begin" => {
                self.part = None;
                let (panel, open) = (w.next()?, w.next()? == "open");
                let (x, width): (f32, f32) = (w.next()?.parse().ok()?, w.next()?.parse().ok()?);
                let output = w.collect::<Vec<_>>().join(" ");
                if output.is_empty() {
                    return None;
                }
                let part = match panel {
                    "controlCenter" => "controlcenter",
                    "notificationCenter" => "notifications",
                    "bar" => bar_panel(x, width, clock(&output))?,
                    _ => return None,
                };
                self.part = Some(part);
                Some((part, Pull::Begin { output, open }))
            }
            "by" => {
                let px: f32 = w.next()?.parse().ok()?;
                Some((self.part?, Pull::By(px))).filter(|_| px.is_finite())
            }
            "end" => Some((self.part.take()?, Pull::End { cancelled: w.next() == Some("1") })),
            _ => None,
        }
    }
}

/// Two fingers sideways on the touchpad over a card: told from a scroll
/// (which goes on to the lists), and from a wheel, which never is one
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Side {
    #[default]
    Idle,
    /// so far, not clear which way
    Unsure(f32, f32),
    /// up or down: a scroll, to its end
    Scroll,
    /// sideways: the fingers' way so far
    Sideways(f32),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Sided {
    /// a scroll: the window's
    No,
    /// the fingers are this far to the right
    By(f32),
    End,
}

impl Side {
    /// `dx`, `dy`: the fingers' way (right and down positive); `finger`: from
    /// a touchpad; `stop`: they lifted
    pub fn feed(&mut self, dx: f32, dy: f32, finger: bool, stop: bool) -> Sided {
        if !finger || stop {
            return self.end();
        }
        match *self {
            Side::Scroll => Sided::No,
            Side::Sideways(x) => {
                *self = Side::Sideways(x + dx);
                Sided::By(x + dx)
            }
            Side::Idle | Side::Unsure(..) => {
                let (x, y) = if let Side::Unsure(x, y) = *self { (x + dx, y + dy) } else { (dx, dy) };
                *self = if x.abs().max(y.abs()) < 8.0 {
                    Side::Unsure(x, y)
                } else if x.abs() > 1.5 * y.abs() {
                    Side::Sideways(x)
                } else {
                    Side::Scroll
                };
                if let Side::Sideways(x) = *self { Sided::By(x) } else { Sided::No }
            }
        }
    }
    /// They lifted, or something else happened
    pub fn end(&mut self) -> Sided {
        match std::mem::take(self) {
            Side::Sideways(_) => Sided::End,
            _ => Sided::No,
        }
    }
}

// ── Slint ───────────────────────────────────────────────────────────────────

/// A crate's generated Slint `Swipe` global, given the maths above
/// (implemented by `swipe_global!`)
pub trait SwipeGlobal {
    fn bind(&self);
}

/// In a surface crate's lib.rs, after its `ui` module (its ui/main.slint
/// exports `Swipe`): `tessera_core::swipe_global!(ui);` Then, for each window
/// made, `ui.global::<ui::Swipe>().bind()`
#[macro_export]
macro_rules! swipe_global {
    ($ui:ident) => {
        impl<'a> $crate::swipe::SwipeGlobal for $ui::Swipe<'a> {
            fn bind(&self) {
                use $crate::swipe::{self, Track};
                // (one finger at a time: one track, and the speed it was let go at)
                let track = std::rc::Rc::new(std::cell::RefCell::new((Track::default(), 0.0f32)));
                self.on_drawn(|raw, both, room| swipe::drawn(raw, both, room));
                self.on_glide(|t, from, to, speed, off| swipe::glide(t, from, to, speed, off));
                self.on_fly_ms(|distance, speed| swipe::fly_ms(distance, speed));
                let t = track.clone();
                self.on_begin(move || *t.borrow_mut() = (Track::default(), 0.0));
                let t = track.clone();
                self.on_follow(move |raw| t.borrow_mut().0.push(swipe::now(), raw));
                let t = track.clone();
                self.on_release(move |raw, width, both| {
                    let mut t = t.borrow_mut();
                    t.1 = t.0.speed(swipe::now());
                    swipe::let_go(raw, t.1, width, both)
                });
                self.on_speed(move || track.borrow().1);
            }
        }
    };
}

#[cfg(test)]
mod tests {
    use super::*;

    fn track(points: &[(f64, f32)]) -> Track {
        let mut t = Track::default();
        points.iter().for_each(|&(ms, x)| t.push(ms, x));
        t
    }

    #[test]
    fn the_speed_is_the_last_moments_and_none_after_a_rest() {
        let t = track(&[(0.0, 0.0), (16.0, 16.0), (32.0, 32.0)]);
        assert!((t.speed(33.0) - 1.0).abs() < 0.01);
        // (the bug: a finger that stopped, then lifted, still counted as flung)
        assert_eq!(t.speed(200.0), 0.0);
        // what it did long before doesn't count
        let t = track(&[(0.0, 500.0), (200.0, 0.0), (216.0, 8.0)]);
        assert!((t.speed(220.0) - 0.5).abs() < 0.01);
        // two events at once: no endless speed
        assert!(track(&[(0.0, 0.0), (0.0, 4.0)]).speed(1.0) <= 0.5);
        assert_eq!(track(&[(0.0, 9.0)]).speed(0.0), 0.0);
        assert_eq!(Track::default().speed(0.0), 0.0);
    }

    #[test]
    fn a_card_goes_past_a_third_or_flung_its_way_only() {
        // distance
        assert_eq!(let_go(130.0, 0.0, 360.0, false), 1);
        assert_eq!(let_go(110.0, 0.0, 360.0, false), 0);
        // speed
        assert_eq!(let_go(40.0, 1.2, 360.0, false), 1);
        assert_eq!(let_go(40.0, 0.5, 360.0, false), 0);
        // going back as it's let go: it stays, however far it was
        assert_eq!(let_go(200.0, -0.6, 360.0, false), 0);
        // the wrong way: never in Glass, both ways in Material
        assert_eq!(let_go(-300.0, -3.0, 360.0, false), 0);
        assert_eq!(let_go(-130.0, 0.0, 360.0, true), -1);
        assert_eq!(let_go(-40.0, -1.2, 360.0, true), -1);
        assert_eq!(let_go(-40.0, 1.2, 360.0, true), 0);
        // not moved: a click
        assert_eq!(let_go(0.0, 0.0, 360.0, true), 0);
    }

    #[test]
    fn the_wrong_way_only_gives() {
        assert_eq!(drawn(120.0, false, 16.0), 120.0);
        assert_eq!(drawn(-120.0, true, 16.0), -120.0);
        let (a, b) = (drawn(-20.0, false, 16.0), drawn(-400.0, false, 16.0));
        assert!(a < 0.0 && b < a && b > -16.0);
        assert_eq!(rubber(0.0, 16.0), 0.0);
    }

    #[test]
    fn letting_go_starts_at_the_fingers_speed_and_ends_in_place() {
        for (from, to, v, off) in [(120.0, 0.0, 300.0, false), (120.0, 0.0, 0.0, false), (60.0, 384.0, 500.0, true), (-60.0, -384.0, -500.0, true), (0.4, 1.0, 1.5, false)] {
            assert!((glide(0.0, from, to, v, off) - from).abs() < 1e-3);
            assert_eq!(glide(1.0, from, to, v, off), to);
            let v0 = (glide(0.001, from, to, v, off) - from) / 0.001;
            assert!((v0 - v).abs() < 0.02 * v.abs().max(200.0), "{v0} for {v}");
            // (nothing seen as it arrives)
            assert!((glide(0.999, from, to, v, off) - to).abs() < 0.01 * (to - from).abs().max(v.abs()));
        }
        // off: always on, never back over the finger, even let go going the other way
        let mut last = 60.0;
        for i in 1..=20 {
            let x = glide(i as f32 / 20.0, 60.0, 384.0, -200.0, true);
            assert!(x >= last);
            last = x;
        }
        assert_eq!(fly_ms(300.0, 0.0), 200.0);
        assert_eq!(fly_ms(300.0, 2.0), 150.0);
        assert_eq!(fly_ms(300.0, 20.0), 90.0);
    }

    #[test]
    fn a_panel_opens_when_pulled_far_or_fast_enough() {
        let pull = |points: &[(f64, f32)], open: bool| {
            let mut h = Held::new(open, 0.0);
            points.iter().for_each(|&(ms, px)| {
                h.to(px, ms);
            });
            let last = points.last().unwrap().0;
            move |after: f64, cancelled: bool| h.end(cancelled, last + after).0
        };
        // slowly: past half, or back up
        assert!(pull(&[(500.0, 60.0), (1000.0, 130.0)], false)(200.0, false));
        assert!(!pull(&[(500.0, 60.0), (1000.0, 90.0)], false)(200.0, false));
        // a quick flick, a short way
        assert!(pull(&[(16.0, 20.0), (32.0, 45.0), (48.0, 75.0)], false)(1.0, false));
        // far, then flicked back up
        assert!(!pull(&[(500.0, 180.0), (516.0, 160.0), (532.0, 130.0)], false)(1.0, false));
        // open, pushed up: far, fast, and not enough
        assert!(!pull(&[(1000.0, -140.0)], true)(200.0, false));
        assert!(!pull(&[(16.0, -20.0), (32.0, -50.0), (48.0, -80.0)], true)(1.0, false));
        assert!(pull(&[(1000.0, -40.0)], true)(200.0, false));
        // cancelled: as it was
        assert!(!pull(&[(1000.0, 200.0)], false)(1.0, true));
        assert!(pull(&[(1000.0, -200.0)], true)(1.0, true));
    }

    #[test]
    fn a_panel_is_where_the_finger_has_it() {
        let mut h = Held::new(false, 0.0);
        assert_eq!(h.to(PANEL_PX / 2.0, 10.0), 0.5);
        assert_eq!(h.to(-50.0, 20.0), 0.0);
        let past = h.to(4.0 * PANEL_PX, 30.0);
        assert!(past > 1.0 && past < 1.12);
    }

    #[test]
    fn a_click_or_a_sideways_drag_is_no_pull() {
        let mut d = Drag::default();
        // a click, with a hand's shake
        d.press(900.0, 15.0, true);
        assert_eq!(d.moved(903.0, 19.0), Step::Pass);
        assert_eq!(d.up(false), Step::Pass);
        // sideways: the window's, for good
        d.press(900.0, 15.0, true);
        assert_eq!(d.moved(920.0, 18.0), Step::Pass);
        assert_eq!(d.moved(920.0, 80.0), Step::Pass);
        // another button, or none
        d.press(900.0, 15.0, false);
        assert_eq!(d.moved(900.0, 80.0), Step::Pass);
        assert_eq!(Drag::default().moved(0.0, 90.0), Step::Pass);
        // down: a pull, from where it was seen to be one
        d.press(900.0, 15.0, true);
        assert_eq!(d.moved(901.0, 27.0), Step::Ask { at: (900.0, 15.0), down: true });
        d.pull(27.0);
        assert_eq!(d.moved(905.0, 127.0), Step::By(100.0));
        assert_eq!(d.up(false), Step::End { cancelled: false });
        assert_eq!(d, Drag::Idle);
        // the window lost the pointer: cancelled
        d.pull(27.0);
        assert_eq!(d.up(true), Step::End { cancelled: true });
        // up
        d.press(900.0, 600.0, true);
        assert_eq!(d.moved(900.0, 580.0), Step::Ask { at: (900.0, 600.0), down: false });
    }

    #[test]
    fn the_bars_right_end_has_the_panels() {
        assert_eq!(bar_panel(1890.0, 1920.0, Some(1800.0)), Some("notifications"));
        assert_eq!(bar_panel(1700.0, 1920.0, Some(1800.0)), Some("controlcenter"));
        assert_eq!(bar_panel(1890.0, 1920.0, None), Some("controlcenter"));
        // the island, the menus
        assert_eq!(bar_panel(960.0, 1920.0, Some(1800.0)), None);
        assert_eq!(bar_panel(40.0, 1920.0, Some(1800.0)), None);
    }

    #[test]
    fn the_touchpads_pulls_from_hyprlands_events() {
        let mut e = Events::default();
        let clock = |_: &str| Some(1800.0);
        assert_eq!(e.read("custom>>tessera:pull by 5", clock), None); // (no beginning)
        assert_eq!(e.read("custom>>tessera:pull begin bar open 1850.0 1920 DP-1\n", clock), Some(("notifications", Pull::Begin { output: "DP-1".into(), open: true })));
        assert_eq!(e.read("custom>>tessera:pull by 42.5\n", clock), Some(("notifications", Pull::By(42.5))));
        assert_eq!(e.read("custom>>tessera:pull by nan\n", clock), None);
        assert_eq!(e.read("custom>>tessera:pull end 0\n", clock), Some(("notifications", Pull::End { cancelled: false })));
        assert_eq!(e.read("custom>>tessera:pull end 0\n", clock), None);
        assert_eq!(e.read("custom>>tessera:pull begin controlCenter close 0 1920 eDP-1", clock), Some(("controlcenter", Pull::Begin { output: "eDP-1".into(), open: false })));
        assert_eq!(e.read("custom>>tessera:pull end 1", clock), Some(("controlcenter", Pull::End { cancelled: true })));
        assert_eq!(e.read("custom>>tessera:pull begin session open 0 1920 DP-1", clock), None);
        assert_eq!(e.read("custom>>something else", clock), None);
        assert_eq!(e.read("workspace>>2", clock), None);
    }

    #[test]
    fn two_fingers_sideways_are_told_from_a_scroll_and_a_wheel() {
        let mut s = Side::default();
        assert_eq!(s.feed(5.0, 1.0, true, false), Sided::No);
        assert_eq!(s.feed(6.0, 1.0, true, false), Sided::By(11.0));
        // (once sideways it stays so)
        assert_eq!(s.feed(4.0, 30.0, true, false), Sided::By(15.0));
        assert_eq!(s.feed(0.0, 0.0, true, true), Sided::End);
        assert_eq!(s, Side::Idle);
        // a scroll that wanders sideways stays a scroll
        assert_eq!(s.feed(1.0, 12.0, true, false), Sided::No);
        assert_eq!(s.feed(40.0, 0.0, true, false), Sided::No);
        assert_eq!(s.feed(0.0, 0.0, true, true), Sided::No);
        // a wheel, tilted or with Shift
        assert_eq!(s.feed(60.0, 0.0, false, false), Sided::No);
        assert_eq!(s, Side::Idle);
        // something else in the middle ends it
        s.feed(20.0, 0.0, true, false);
        assert_eq!(s.end(), Sided::End);
    }
}
