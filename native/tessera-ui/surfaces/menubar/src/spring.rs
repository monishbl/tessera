//! The HUD level's spring, stepped here rather than by a Slint `animate`.
//!
//! IslandEvent.qml's hudBar width runs on a Qt SpringAnimation (spring 5,
//! damping 0.4, epsilon 0.5 px, mass 1). A new target while it moves keeps
//! the speed it has: a held volume key (a step every ~40 ms) glides on. A
//! Slint `animate` starts over at every change instead, from rest on its
//! curve, so the bar braked at each step and the HUD stuttered while a key
//! was held (18 Nov). This is Qt's own step (16 ms; the value moves
//! `velocity * 16 / 1000` each step) with the frames in between drawn
//! between two steps, so 60 and 120 Hz show the same motion.

/// The island and its HUD move at once, no spring: Reduce motion, or
/// battery saver (which turns Reduce motion on, and draws 60 frames a second
/// at most)
pub fn still(cfg: &serde_json::Value, saver: bool) -> bool {
    saver || cfg["appearance"]["reduceMotion"].as_bool().unwrap_or(false)
}

/// Qt's step, ms
pub const STEP_MS: f64 = 16.0;

/// The least damping that never passes the target, for Qt's 16 ms step
/// (the double root of z² - (2 - d - k·h)z + (1 - d))
pub fn critical(spring: f64) -> f64 {
    let u = 1.0 - (spring * STEP_MS / 1000.0).sqrt();
    1.0 - u * u
}

/// The longest frame the island's size moves by: after a stall (its content
/// just made) it goes on from where it was, not from where it would be
/// (three frames at 60 Hz: at 34 ms, two dropped frames in a row already
/// put it behind the clock, and it opened in slow motion; 24 Dec)
pub const FRAME_MAX_MS: f64 = 50.0;

/// The island's spring and its damping while it grows, by the motion setting
/// (QML's Subtle 5.0/0.36, Expressive 4.2/0.26 and Snappy 7.28/0.54). It is
/// there in about 130-200 ms and passes its size once: Expressive by 6 %,
/// Subtle by 3 %, Snappy and Material not at all (24 Dec: Expressive was the
/// slowest of the three, 290 ms with no bounce). Shrinking never does (`aim`).
pub fn island(snappy: bool, expressive: bool) -> (f64, f64) {
    if snappy {
        (7.28, 0.54)
    } else if expressive {
        (7.0, 0.40)
    } else {
        (6.5, 0.42)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Spring {
    pub spring: f64,
    pub damping: f64,
    /// stops (at its target) once nearer than this and slower than this
    pub epsilon: f64,
    /// where the last whole step left it, and where the one before did
    x: f64,
    prev: f64,
    v: f64,
    target: f64,
    /// ms into the next step
    acc: f64,
    moving: bool,
    /// stops at its target rather than pass it (`aim`, shrinking)
    stop_at: bool,
}

impl Spring {
    /// At rest at `x`. Units are the caller's (Qt's are pixels: its epsilon
    /// 0.5 px is given in the same unit)
    pub fn at(x: f64, spring: f64, damping: f64, epsilon: f64) -> Self {
        Self { spring, damping, epsilon, x, prev: x, v: 0.0, target: x, acc: 0.0, moving: false, stop_at: false }
    }

    /// A new target: from where it is, with the speed it has
    pub fn retarget(&mut self, to: f64) {
        if (to - self.target).abs() > f64::EPSILON {
            self.target = to;
            self.moving = true;
        }
    }

    /// The island's size: growing, on `damping` (one small overshoot);
    /// shrinking, with none at all. The spring that gave a lively opening
    /// (4.2/0.26, 16 % past its size) took a closing island from 300 px to
    /// -11 and back up to 31 of its 26: it vanished, came back and went again
    /// (24 Dec). The speed it has is kept either way.
    pub fn aim(&mut self, to: f64, damping: f64) {
        if (to - self.target).abs() <= f64::EPSILON {
            return;
        }
        self.stop_at = to < self.value();
        self.damping = if self.stop_at { critical(self.spring) } else { damping };
        self.retarget(to);
    }

    /// Straight there, at rest (Material's slider, Reduce motion)
    pub fn jump(&mut self, to: f64) {
        *self = Self::at(to, self.spring, self.damping, self.epsilon);
    }

    pub fn target(&self) -> f64 {
        self.target
    }

    pub fn moving(&self) -> bool {
        self.moving
    }

    /// `ms` later: the whole steps that fit, the remainder kept for next time
    pub fn advance(&mut self, ms: f64) {
        if !self.moving {
            return;
        }
        // (a frame after a long gap, a hidden window: at most a second of steps)
        self.acc += ms.clamp(0.0, 1000.0);
        while self.acc >= STEP_MS {
            self.acc -= STEP_MS;
            self.prev = self.x;
            let diff = self.target - self.x;
            self.v += self.spring * diff - self.damping * self.v;
            self.x += self.v * STEP_MS / 1000.0;
            if self.stop_at && self.x <= self.target {
                self.jump(self.target);
                return;
            }
            if (self.target - self.x).abs() < self.epsilon && self.v.abs() < self.epsilon {
                self.jump(self.target);
                return;
            }
        }
    }

    /// The value to draw now: between the last two steps
    pub fn value(&self) -> f64 {
        if !self.moving {
            return self.x;
        }
        let f = self.acc / STEP_MS;
        self.prev + (self.x - self.prev) * f
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// IslandEvent.qml's hudBar, in pixels of a 280 px bar
    fn hud(x: f64) -> Spring {
        Spring::at(x, 5.0, 0.4, 0.5)
    }

    fn settle(s: &mut Spring, frame_ms: f64) -> f64 {
        let mut t = 0.0;
        while s.moving() && t < 5000.0 {
            s.advance(frame_ms);
            t += frame_ms;
        }
        t
    }

    #[test]
    fn a_key_step_settles_as_qt_does() {
        // (a 5% step of a 280 px bar, 14 px: Qt stops it at 256 ms)
        let mut s = hud(100.0);
        s.retarget(114.0);
        let t = settle(&mut s, STEP_MS);
        assert!((t - 256.0).abs() <= STEP_MS, "{t}");
        assert_eq!(s.value(), 114.0);
    }

    #[test]
    fn sixty_and_one_twenty_hz_follow_the_same_curve() {
        let (mut a, mut b) = (hud(0.0), hud(0.0));
        a.retarget(50.0);
        b.retarget(50.0);
        for _ in 0..20 {
            a.advance(1000.0 / 60.0);
            b.advance(1000.0 / 120.0);
            b.advance(1000.0 / 120.0);
            assert!((a.value() - b.value()).abs() < 1e-9);
        }
    }

    #[test]
    fn frames_between_steps_move_on_smoothly() {
        let mut s = hud(0.0);
        s.retarget(100.0);
        let mut last = s.value();
        // 120 Hz: every frame is a little further, none goes back or jumps
        for _ in 0..12 {
            s.advance(1000.0 / 120.0);
            let v = s.value();
            assert!(v >= last, "{v} < {last}");
            assert!(v - last < 25.0, "a jump of {}", v - last);
            last = v;
        }
    }

    #[test]
    fn a_new_target_keeps_the_speed() {
        // a held key: a step every 40 ms; the bar never slows to a stop
        // between them (the Slint animation began each step from rest)
        let mut s = hud(280.0);
        let mut target = 280.0;
        let mut speeds = Vec::new();
        let mut last = s.value();
        for frame in 0..60 {
            if frame % 5 == 0 && frame < 40 {
                target -= 14.0;
                s.retarget(target);
            }
            s.advance(8.0);
            let v = s.value();
            if (10..40).contains(&frame) {
                speeds.push(last - v);
            }
            last = v;
        }
        // (while the key is held it keeps moving down, every frame)
        assert!(speeds.iter().all(|&d| d > 0.2), "{speeds:?}");
    }

    #[test]
    fn every_real_frame_moves_it() {
        // the island opening (26 → 180 px high, Subtle's spring) at the
        // displays' real frame times: each frame shows a new size until it
        // is nearly there (18 Nov: the laptop saw it change every 4th frame)
        for frame_ms in [1000.0 / 60.0, 1000.0 / 120.0, 16.9, 8.1] {
            let mut s = Spring::at(26.0, 5.0, 0.36, 0.01);
            s.retarget(180.0);
            let mut last = s.value();
            let mut still = 0;
            for _ in 0..(200.0 / frame_ms) as usize {
                s.advance(frame_ms);
                let v = s.value();
                if (v - last).abs() < 0.05 {
                    still += 1;
                }
                last = v;
            }
            // (the first frame may sit at the start: the step before is the start)
            assert!(still <= 1, "{frame_ms} ms frames: {still} frames without a move");
        }
    }

    #[test]
    fn it_ticks_every_frame_until_settled_then_stops() {
        // (the frame timer runs while `moving`: every frame of the opening,
        // and with half a pixel's epsilon not a second of sub-pixel tail)
        for frame_ms in [1000.0 / 60.0, 1000.0 / 120.0] {
            let mut s = Spring::at(26.0, 5.0, 0.36, 0.5);
            s.retarget(263.0);
            let mut frames = 0;
            while s.moving() {
                s.advance(frame_ms);
                frames += 1;
                assert!(frames < 1000);
            }
            let ms = frames as f64 * frame_ms;
            assert!((150.0..700.0).contains(&ms), "{frame_ms}: settled after {ms} ms");
            assert_eq!(s.value(), 263.0);
        }
    }

    #[test]
    fn reduce_motion_and_saver_snap() {
        use serde_json::json;
        assert!(!still(&json!({}), false));
        assert!(still(&json!({}), true));
        assert!(still(&json!({"appearance": {"reduceMotion": true}}), false));
        assert!(!still(&json!({"appearance": {"reduceMotion": false}}), false));
    }

    #[test]
    fn the_island_bounces_once_opening_never_closing() {
        for (snappy, expressive) in [(false, false), (false, true), (true, true)] {
            let (k, d) = island(snappy, expressive);
            for frame_ms in [1000.0 / 60.0, 1000.0 / 120.0, FRAME_MAX_MS] {
                // opening: quickly there, past its size once and by a little
                // (Expressive shows it, Snappy doesn't), no second dip
                let mut s = Spring::at(26.0, k, d, 0.5);
                s.aim(300.0, d);
                let (mut top, mut ms, mut there, mut dip) = (0.0_f64, 0.0, None, f64::MAX);
                while s.moving() {
                    s.advance(frame_ms);
                    ms += frame_ms;
                    top = top.max(s.value());
                    if there.is_none() && s.value() >= 0.95 * 300.0 {
                        there = Some(ms);
                    }
                    if there.is_some() && s.value() < top {
                        dip = dip.min(s.value());
                    }
                }
                let past = (top - 300.0) / 274.0;
                assert!(past <= 0.08, "{k}/{d}: up to {top}");
                assert!(!expressive || snappy || past >= 0.04, "{k}/{d}: no bounce to see, {top}");
                assert!(there.is_some_and(|t| t <= 201.0), "{k}/{d}: there after {there:?} ms");
                assert!(dip >= 298.0, "{k}/{d}: dips to {dip}");
                assert!(ms < 700.0, "{k}/{d}: opened in {ms} ms");
                // closing, at rest or caught still opening: down, never under
                // its size, and never up again (it blinked out and back)
                for caught in [1000.0, 80.0] {
                    let mut s = Spring::at(26.0, k, d, 0.5);
                    s.aim(300.0, d);
                    s.advance(caught);
                    s.aim(26.0, d);
                    let (mut last, mut down) = (s.value(), false);
                    while s.moving() {
                        s.advance(frame_ms);
                        let v = s.value();
                        assert!(v >= 26.0, "{k}/{d}: under its size, {v}");
                        down |= v < last;
                        assert!(!down || v <= last + 1e-9, "{k}/{d}: back up, {last} to {v}");
                        last = v;
                    }
                    assert_eq!(s.value(), 26.0);
                }
            }
        }
    }

    #[test]
    fn jump_and_rest() {
        let mut s = hud(10.0);
        assert!(!s.moving());
        s.retarget(10.0);
        assert!(!s.moving());
        s.retarget(20.0);
        s.jump(30.0);
        assert!(!s.moving());
        assert_eq!(s.value(), 30.0);
        // (a huge gap between frames: at most a second of steps, then rest)
        s.retarget(200.0);
        s.advance(60_000.0);
        assert!(!s.moving());
        assert_eq!(s.value(), 200.0);
    }
}
