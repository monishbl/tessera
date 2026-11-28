//! Talking to Tessera (voice2, 28 Nov): how the voice key, the mic button
//! and the wake word start and stop listening (the talk modes), when the
//! end of speech is heard (endpointing, from the recognizer's voice
//! detection), the cues' settings, and the settings' move from before.
//! The host's voice service (host/desktop screen/voice.rs) drives it; the
//! recognizer is shell/assets/scripts/stt.py.
//!
//! Talk modes (`voice.talkMode`, Settings → AI & Sidebar → Voice):
//! - `tap` (the default): a tap of Super+J (or the mic button) starts
//!   listening, and it stops by itself about a second after you stop
//!   talking. Held, the key is push-to-talk: it stops when let go.
//! - `hold`: only while the key is held. A tap says how.
//! - `wake`: "Hey Tessera" starts it (on this computer), and the key
//!   works as in `tap`.
//! A press (or the wake word) while an answer is spoken stops the speech
//! and listens (barge-in: the host stops the speech whenever it listens).

use serde_json::{json, Value};

/// Held at least this long, the key is push-to-talk (stops on release)
pub const HOLD_MS: i64 = 400;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Tap,
    Hold,
    Wake,
}

impl Mode {
    pub fn from_word(s: &str) -> Mode {
        match s {
            "hold" => Mode::Hold,
            "wake" => Mode::Wake,
            _ => Mode::Tap,
        }
    }
    pub fn word(self) -> &'static str {
        match self {
            Mode::Tap => "tap",
            Mode::Hold => "hold",
            Mode::Wake => "wake",
        }
    }
}

/// The talk mode chosen (`voice.talkMode`, tap)
pub fn mode(cfg: &Value) -> Mode {
    Mode::from_word(cfg["voice"]["talkMode"].as_str().unwrap_or("tap"))
}

/// What started the listening
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Why {
    Key,
    Mic,
    Wake,
    /// Conversation mode: a moment's listening after a spoken answer
    Follow,
}

/// What the host does
#[derive(Clone, Debug, PartialEq)]
pub enum Act {
    Nothing,
    /// listen; `auto_stop`: the end of speech stops it
    Listen { why: Why, auto_stop: bool },
    /// stop listening and turn what was said into text
    Stop,
    /// stop listening, nothing done (nothing was said; quietly)
    Drop,
    /// stop listening, nothing done, and say how (hold mode tapped)
    Hint(&'static str),
}

/// The listening's keys and ends, for one voice service
#[derive(Clone, Debug, Default)]
pub struct Talk {
    pub listening: bool,
    pub auto_stop: bool,
    pub why: Option<Why>,
    /// the key's press (ms) while it's down
    down_at: Option<i64>,
    /// this press stopped a listening: its release does nothing
    press_stopped: bool,
}

impl Talk {
    pub fn held(&self) -> bool {
        self.down_at.is_some()
    }

    fn listen(&mut self, why: Why, auto_stop: bool) -> Act {
        self.listening = true;
        self.auto_stop = auto_stop;
        self.why = Some(why);
        Act::Listen { why, auto_stop }
    }

    /// The listening ended elsewhere (stopped, dropped, a time limit, an error)
    pub fn ended(&mut self) {
        self.listening = false;
        self.why = None;
    }

    /// Super+J went down
    pub fn press(&mut self, mode: Mode, now: i64) -> Act {
        if self.down_at.is_some() {
            return Act::Nothing; // (the key repeating)
        }
        self.down_at = Some(now);
        self.press_stopped = false;
        if self.listening {
            // (pressed again while it listens: that's the end)
            self.press_stopped = true;
            self.ended();
            return Act::Stop;
        }
        self.listen(Why::Key, mode != Mode::Hold)
    }

    /// Super+J came back up
    pub fn release(&mut self, mode: Mode, now: i64) -> Act {
        let Some(at) = self.down_at.take() else { return Act::Nothing };
        if self.press_stopped || !self.listening || self.why != Some(Why::Key) {
            return Act::Nothing;
        }
        if now - at >= HOLD_MS {
            // (push-to-talk, in every mode)
            self.ended();
            return Act::Stop;
        }
        match mode {
            Mode::Hold => {
                self.ended();
                Act::Hint("Hold Super+J while you talk")
            }
            // (tapped: it listens on, and stops when you do)
            Mode::Tap | Mode::Wake => Act::Nothing,
        }
    }

    /// The mic button: one click listens (it stops by itself), a click while it listens stops it
    pub fn mic(&mut self) -> Act {
        if self.listening {
            self.ended();
            return Act::Stop;
        }
        self.listen(Why::Mic, true)
    }

    /// "Hey Tessera" was heard
    pub fn wake(&mut self, mode: Mode) -> Act {
        if mode != Mode::Wake || self.listening {
            return Act::Nothing;
        }
        self.listen(Why::Wake, true)
    }

    /// Conversation mode's follow-up
    pub fn follow(&mut self) -> Act {
        if self.listening {
            return Act::Nothing;
        }
        self.listen(Why::Follow, true)
    }

    /// The endpointer heard the speech end (`spoke`: anything more than a cough)
    pub fn speech_end(&mut self, spoke: bool) -> Act {
        // (push-to-talk: held, it's the release that ends it)
        if !self.listening || !self.auto_stop || (self.down_at.is_some() && self.why == Some(Why::Key)) {
            return Act::Nothing;
        }
        self.ended();
        if spoke {
            Act::Stop
        } else {
            Act::Drop
        }
    }
}

// ── Endpointing ─────────────────────────────────────────────────────────

/// When someone has stopped talking, from the recognizer's voice detection
/// (Silero VAD, a 50 ms frame at a time: speech or not)
#[derive(Clone, Debug)]
pub struct Endpoint {
    elapsed_ms: u32,
    spoke_ms: u32,
    quiet_ms: u32,
    nothing_ms: u32,
}

impl Default for Endpoint {
    fn default() -> Self {
        Endpoint::new(Endpoint::NOTHING_MS)
    }
}

impl Endpoint {
    pub const FRAME_MS: u32 = 50;
    /// This much silence after speech ends it (measured end to end with the
    /// recognizer's voice detection: ~1.2 s after the last word in a room)…
    pub const QUIET_MS: u32 = 900;
    /// …a little more after only a word or two ("Open… Firefox")
    pub const SHORT_QUIET_MS: u32 = 1200;
    pub const SHORT_SPEECH_MS: u32 = 700;
    /// A cough or a click isn't speech
    pub const MIN_SPEECH_MS: u32 = 250;
    /// Nothing said this long: it gives up
    pub const NOTHING_MS: u32 = 6000;
    /// (a follow-up listened for: shorter)
    pub const FOLLOW_NOTHING_MS: u32 = 4000;

    pub fn new(nothing_ms: u32) -> Endpoint {
        Endpoint { elapsed_ms: 0, spoke_ms: 0, quiet_ms: 0, nothing_ms }
    }

    /// The silence that ends it now
    pub fn quiet_needed(&self) -> u32 {
        if self.spoke_ms < Self::SHORT_SPEECH_MS {
            Self::SHORT_QUIET_MS
        } else {
            Self::QUIET_MS
        }
    }

    /// One frame: Some(spoke) once it's over
    pub fn feed(&mut self, speech: bool) -> Option<bool> {
        self.elapsed_ms += Self::FRAME_MS;
        if speech {
            self.spoke_ms += Self::FRAME_MS;
            self.quiet_ms = 0;
        } else {
            self.quiet_ms += Self::FRAME_MS;
        }
        if self.spoke() {
            (self.quiet_ms >= self.quiet_needed()).then_some(true)
        } else {
            (self.elapsed_ms >= self.nothing_ms).then_some(false)
        }
    }

    /// Was anything said (more than a cough)?
    pub fn spoke(&self) -> bool {
        self.spoke_ms >= Self::MIN_SPEECH_MS
    }
}

// ── Cues ────────────────────────────────────────────────────────────────

/// The soft start and stop chimes: `voice.chimes` (on), the shell's sounds
/// on (Settings → Notifications → Sound effects), and no Focus on
pub fn chimes_on(cfg: &Value, focus_on: bool) -> bool {
    cfg["voice"]["chimes"].as_bool().unwrap_or(true) && cfg["sounds"]["enabled"].as_bool().unwrap_or(true) && !focus_on
}

/// The quiet thinking tone while a voice question's answer is worked out:
/// `tts.thinkingTone` (on), and the shell's sounds on
pub fn thinking_tone_on(cfg: &Value) -> bool {
    cfg["tts"]["thinkingTone"].as_bool().unwrap_or(true) && cfg["sounds"]["enabled"].as_bool().unwrap_or(true)
}

// ── The recognizers ─────────────────────────────────────────────────────

/// A speech recognizer stt.py can download and run (its files and sums are there)
pub struct Recognizer {
    pub id: &'static str,
    pub label: &'static str,
    pub detail: &'static str,
    pub download_mb: u32,
}

/// The best first (stt.py MODELS has the same ids)
pub const RECOGNIZERS: &[Recognizer] = &[
    Recognizer { id: "parakeet", label: "Parakeet", detail: "NVIDIA's Parakeet TDT 0.6B, int8: the most accurate in English", download_mb: 660 },
    Recognizer { id: "moonshine", label: "Moonshine", detail: "Useful Sensors' Moonshine Base, int8: smaller and quicker, less accurate in noise", download_mb: 290 },
];

pub fn recognizer(id: &str) -> &'static Recognizer {
    RECOGNIZERS.iter().find(|r| r.id == id).unwrap_or(&RECOGNIZERS[0])
}

/// The recognizer chosen (`voice.recognizer`, parakeet)
pub fn chosen_recognizer(cfg: &Value) -> &'static Recognizer {
    recognizer(cfg["voice"]["recognizer"].as_str().unwrap_or("parakeet"))
}

// ── The settings' move (28 Nov) ─────────────────────────────────────────

/// One change to the settings file
#[derive(Clone, Debug, PartialEq)]
pub enum Edit {
    Set(&'static str, Value),
    Remove(&'static str),
}

/// From before: the wake word's switch (`voice.wakeWord`) became the talk
/// mode `wake`; the spoken filler (`tts.filler`) is gone, and a filler
/// turned off turns the thinking tone that replaced it off too. Nothing
/// for a file without the old keys (so it runs on every start).
pub fn migrate(cfg: &Value) -> Vec<Edit> {
    let mut out = Vec::new();
    if let Some(w) = cfg["voice"].get("wakeWord") {
        if w.as_bool() == Some(true) && !cfg["voice"]["talkMode"].is_string() {
            out.push(Edit::Set("voice.talkMode", json!("wake")));
        }
        out.push(Edit::Remove("voice.wakeWord"));
    }
    if let Some(f) = cfg["tts"].get("filler") {
        if f.as_bool() == Some(false) && cfg["tts"].get("thinkingTone").is_none() {
            out.push(Edit::Set("tts.thinkingTone", json!(false)));
        }
        out.push(Edit::Remove("tts.filler"));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tap_listens_until_you_stop_talking() {
        let mut t = Talk::default();
        assert_eq!(t.press(Mode::Tap, 1000), Act::Listen { why: Why::Key, auto_stop: true });
        // (a quick tap: it listens on)
        assert_eq!(t.release(Mode::Tap, 1100), Act::Nothing);
        assert!(t.listening);
        assert_eq!(t.speech_end(true), Act::Stop);
        assert!(!t.listening);
        // (nothing said: dropped quietly)
        t.press(Mode::Tap, 5000);
        t.release(Mode::Tap, 5050);
        assert_eq!(t.speech_end(false), Act::Drop);
    }

    #[test]
    fn tap_twice_stops_and_holding_is_push_to_talk() {
        let mut t = Talk::default();
        t.press(Mode::Tap, 0);
        t.release(Mode::Tap, 100);
        assert_eq!(t.press(Mode::Tap, 900), Act::Stop);
        // (that press's release does nothing)
        assert_eq!(t.release(Mode::Tap, 950), Act::Nothing);
        assert!(!t.listening);
        // held: the end of speech waits for the release
        t.press(Mode::Tap, 2000);
        assert_eq!(t.speech_end(true), Act::Nothing);
        assert!(t.listening && t.held());
        assert_eq!(t.release(Mode::Tap, 2000 + HOLD_MS + 1500), Act::Stop);
        // (the key repeating while held)
        t.press(Mode::Tap, 9000);
        assert_eq!(t.press(Mode::Tap, 9030), Act::Nothing);
    }

    #[test]
    fn hold_mode_only_while_held() {
        let mut t = Talk::default();
        assert_eq!(t.press(Mode::Hold, 0), Act::Listen { why: Why::Key, auto_stop: false });
        // (no auto-stop: a pause while held doesn't end it)
        assert_eq!(t.speech_end(true), Act::Nothing);
        assert_eq!(t.release(Mode::Hold, 3000), Act::Stop);
        // a tap says how
        t.press(Mode::Hold, 5000);
        assert!(matches!(t.release(Mode::Hold, 5100), Act::Hint(_)));
        assert!(!t.listening);
        // the mic button still listens by itself
        assert_eq!(t.mic(), Act::Listen { why: Why::Mic, auto_stop: true });
        assert_eq!(t.speech_end(true), Act::Stop);
    }

    #[test]
    fn wake_word_only_in_wake_mode_and_the_key_still_works() {
        let mut t = Talk::default();
        assert_eq!(t.wake(Mode::Tap), Act::Nothing);
        assert_eq!(t.wake(Mode::Hold), Act::Nothing);
        assert_eq!(t.wake(Mode::Wake), Act::Listen { why: Why::Wake, auto_stop: true });
        // (heard again while it listens: nothing)
        assert_eq!(t.wake(Mode::Wake), Act::Nothing);
        // Super+J while the wake word's listening: stops it
        assert_eq!(t.press(Mode::Wake, 100), Act::Stop);
        assert_eq!(t.release(Mode::Wake, 200), Act::Nothing);
        // and taps as in tap mode
        assert_eq!(t.press(Mode::Wake, 1000), Act::Listen { why: Why::Key, auto_stop: true });
        assert_eq!(t.release(Mode::Wake, 1100), Act::Nothing);
        assert_eq!(t.speech_end(true), Act::Stop);
    }

    #[test]
    fn mic_button_and_follow_up() {
        let mut t = Talk::default();
        t.mic();
        assert_eq!(t.mic(), Act::Stop);
        assert_eq!(t.follow(), Act::Listen { why: Why::Follow, auto_stop: true });
        assert_eq!(t.follow(), Act::Nothing);
        // (the release of a key pressed before the mic: nothing)
        let mut t = Talk::default();
        t.mic();
        assert_eq!(t.release(Mode::Tap, 10), Act::Nothing);
        assert!(t.listening);
        t.ended();
        assert_eq!(t.speech_end(true), Act::Nothing);
    }

    fn run(e: &mut Endpoint, speech: bool, ms: u32) -> Option<bool> {
        let mut got = None;
        for _ in 0..ms / Endpoint::FRAME_MS {
            got = got.or(e.feed(speech));
        }
        got
    }

    #[test]
    fn endpointing_thresholds() {
        // a phrase, then one second of quiet: over
        let mut e = Endpoint::default();
        assert_eq!(run(&mut e, true, 1500), None);
        assert_eq!(run(&mut e, false, Endpoint::QUIET_MS - 50), None);
        assert_eq!(e.feed(false), Some(true));
        // a pause shorter than that keeps it going
        let mut e = Endpoint::default();
        run(&mut e, true, 1000);
        assert_eq!(run(&mut e, false, 700), None);
        assert_eq!(run(&mut e, true, 500), None);
        assert_eq!(run(&mut e, false, Endpoint::QUIET_MS - 50), None);
        assert_eq!(e.feed(false), Some(true));
        // after only a word: 1.2 s
        let mut e = Endpoint::default();
        run(&mut e, true, 400);
        assert_eq!(e.quiet_needed(), Endpoint::SHORT_QUIET_MS);
        assert_eq!(run(&mut e, false, 1150), None);
        assert_eq!(e.feed(false), Some(true));
        // a cough isn't speech: it waits until nothing's been said for 6 s
        let mut e = Endpoint::default();
        run(&mut e, true, 200);
        assert!(!e.spoke());
        assert_eq!(run(&mut e, false, Endpoint::NOTHING_MS - 250), None);
        assert_eq!(e.feed(false), Some(false));
        // a follow-up gives up sooner
        let mut e = Endpoint::new(Endpoint::FOLLOW_NOTHING_MS);
        assert_eq!(run(&mut e, false, Endpoint::FOLLOW_NOTHING_MS), Some(false));
        // within the asked 0.8–1.2 s
        assert!((800..=1200).contains(&Endpoint::QUIET_MS) && (800..=1200).contains(&Endpoint::SHORT_QUIET_MS));
    }

    #[test]
    fn the_settings_move() {
        // a file Config.qml wrote: both old keys at their defaults
        let cfg = json!({"voice": {"wakeWord": false, "ai": true}, "tts": {"filler": true, "engine": "kokoro"}});
        assert_eq!(migrate(&cfg), vec![Edit::Remove("voice.wakeWord"), Edit::Remove("tts.filler")]);
        // the wake word on, the filler off
        let cfg = json!({"voice": {"wakeWord": true}, "tts": {"filler": false}});
        assert_eq!(migrate(&cfg), vec![Edit::Set("voice.talkMode", json!("wake")), Edit::Remove("voice.wakeWord"), Edit::Set("tts.thinkingTone", json!(false)), Edit::Remove("tts.filler")]);
        // a talk mode chosen already wins; a thinking tone set already stays
        let cfg = json!({"voice": {"wakeWord": true, "talkMode": "hold"}, "tts": {"filler": false, "thinkingTone": true}});
        assert_eq!(migrate(&cfg), vec![Edit::Remove("voice.wakeWord"), Edit::Remove("tts.filler")]);
        // moved already: nothing
        assert!(migrate(&json!({"voice": {"talkMode": "tap"}, "tts": {}})).is_empty());
        assert!(migrate(&json!({})).is_empty());
        assert!(migrate(&Value::Null).is_empty());
    }

    #[test]
    fn modes_and_cues_from_the_settings() {
        assert_eq!(mode(&json!({})), Mode::Tap);
        assert_eq!(mode(&json!({"voice": {"talkMode": "hold"}})), Mode::Hold);
        assert_eq!(mode(&json!({"voice": {"talkMode": "wake"}})), Mode::Wake);
        assert_eq!(mode(&json!({"voice": {"talkMode": "x"}})), Mode::Tap);
        assert!(chimes_on(&json!({}), false));
        assert!(!chimes_on(&json!({}), true));
        assert!(!chimes_on(&json!({"voice": {"chimes": false}}), false));
        assert!(!chimes_on(&json!({"sounds": {"enabled": false}}), false));
        assert!(thinking_tone_on(&json!({})));
        assert!(!thinking_tone_on(&json!({"tts": {"thinkingTone": false}})));
        assert_eq!(chosen_recognizer(&json!({})).id, "parakeet");
        assert_eq!(chosen_recognizer(&json!({"voice": {"recognizer": "moonshine"}})).id, "moonshine");
    }
}
