//! Voice commands: hold Super+J, say what to do ("open Firefox", "go to
//! space 3", "set a timer for 10 minutes", "turn off Wi-Fi"), let go. Or
//! say "Hey Tessera" when the wake word is on (voice_wake.rs; off unless
//! turned on in Settings → Keyboard → Voice commands).
//!
//! What's said is recorded and turned into text on this computer, with
//! dictation's own recorder and whisper.cpp model (dictation.rs `record`,
//! assets/scripts/dictate.py). Then:
//!   1. the fast local rules (voice_intent::parse) know the common commands;
//!   2. anything else goes to the assistant (host/desktop assistant/: a
//!      model on this computer first, with the same allow-listed actions as
//!      its tools; it asks before anything goes to a cloud model), which
//!      answers in the island (`assistant.heard`); voice.ai off: it doesn't.
//!   3. Risky actions (voice_intent::needs_confirm: closing or quitting apps,
//!      turning a connection off, changing a setting) wait for a click on Yes
//!      or a spoken "yes" (press the key again and say it); the rest run
//!      after a moment with Undo ("I'll open Firefox"). voice_exec::run does them.
//!
//! The island shows it with dictation's live activity (island_live.rs and
//! the menu bar read this service's state, `voice`): the listening wave,
//! then the words as recognised, then "I'll <action>" with Undo, or the
//! question with Yes. The state's `phase` says listening | hearing |
//! pending (Undo) | confirm (Yes) | said (a short answer); its `stage` is the dictation card's
//! (listening | writing | done).
//!
//! Calls and IPC (`voice`), for the keys and for others (the island assistant):
//!   pressed | released | escape     the shortcut, and Esc
//!   start | stop | cancel           listening, by hand
//!   undo | now | confirm            the card's buttons (confirm [true|false])
//!   text [words]                    words typed or heard elsewhere: the same rules, the assistant, policy
//!   run [action json]               an action from elsewhere: checked, then the same policy
//!   say [title, detail, ms]         a short answer in the card

use super::dictation_live::Tap;
use super::util;
use super::voice_exec;
use super::voice_intent::{self as intent, Action, Endpoint, Reject};
use super::voice_wake::Wake;
use serde_json::{json, Value};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use tessera_core::host::{Host, Service};

/// Held longer than this: it stops on release (as dictation)
const HOLD_MS: i64 = 400;
/// A command is short: listening stops by itself after this
const MAX_SECONDS: u64 = 30;
/// "I'll open Firefox": Undo for this long, then it's done
pub const UNDO_MS: u64 = 3000;
/// A question (Yes, Send) waits this long, then it's dropped
pub const ASK_MS: u64 = 20_000;
/// A short answer shows this long
const SAID_MS: u64 = 3500;
/// The menu bar's card tells dictations apart by their number: voice's are
/// counted from here
const SESSION_BASE: u64 = 1_000_000;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Phase {
    Idle,
    Listening,
    /// the words being turned into text
    Hearing,
    /// "I'll <action>" (Undo)
    Pending,
    /// "<Action>?" (Yes)
    Confirm,
    /// a short answer ("Couldn't find Spotify")
    Said,
}

impl Phase {
    pub fn name(self) -> &'static str {
        match self {
            Phase::Idle => "",
            Phase::Listening => "listening",
            Phase::Hearing => "hearing",
            Phase::Pending => "pending",
            Phase::Confirm => "confirm",
            Phase::Said => "said",
        }
    }
    /// The dictation card's stage: the wave, the dots, or the words and a title
    pub fn stage(self) -> &'static str {
        match self {
            Phase::Idle => "",
            Phase::Listening => "listening",
            Phase::Hearing => "writing",
            Phase::Pending | Phase::Confirm | Phase::Said => "done",
        }
    }
}

// Messages from its threads and timers
struct RecorderExit(String);
struct Transcribed(String);
struct Limit(u64);
/// a phase's time is up (for that turn of `gen`)
struct PhaseEnd(u64);
/// the wake word's listening heard the speech end (and whether anything was said)
struct SpeechEnd(u64, bool);
struct WakeHeard(String);
/// a screenshot after the island has gone
struct Later(Action);

pub struct VoiceSvc {
    phase: Phase,
    session: u64,
    started_at: i64,
    pressed_at: i64,
    /// hold | toggle | wake
    mode: &'static str,
    wav: String,
    rec_pid: Option<i32>,
    tr_pid: Option<i32>,
    cancelled: bool,
    /// each turn's number: a timer or a thread from an older one is ignored
    gen: u64,
    tap: Option<Tap>,
    /// the words as recognised
    heard: String,
    title: String,
    hint: String,
    icon: String,
    pending: Option<Action>,
    /// a question asked ("Close Firefox?"), kept while you press the key again to say yes
    awaiting: Option<Action>,
    wake: Option<Wake>,
    locked: bool,
}

impl Default for VoiceSvc {
    fn default() -> Self {
        Self::new()
    }
}

impl VoiceSvc {
    pub fn new() -> Self {
        Self {
            phase: Phase::Idle,
            session: 0,
            started_at: 0,
            pressed_at: 0,
            mode: "toggle",
            wav: String::new(),
            rec_pid: None,
            tr_pid: None,
            cancelled: false,
            gen: 0,
            tap: None,
            heard: String::new(),
            title: String::new(),
            hint: String::new(),
            icon: "microphone".into(),
            pending: None,
            awaiting: None,
            wake: None,
            locked: false,
        }
    }

    fn publish(&self, h: &mut Host) {
        h.set_state(
            "voice",
            json!({
                "stage": self.phase.stage(), "phase": self.phase.name(), "voice": true,
                "session": SESSION_BASE + self.session, "startedAt": self.started_at, "maxSeconds": MAX_SECONDS,
                "mode": if self.phase == Phase::Listening && self.pressed_at != 0 { "hold" } else { self.mode },
                "typed": self.heard, "title": self.title, "status": self.hint, "hint": self.hint, "icon": self.icon,
                "pending": self.pending.as_ref().or(self.awaiting.as_ref()).map(intent::to_json),
                "wakeWord": self.wake.is_some(),
            }),
        );
    }

    fn set(&mut self, h: &mut Host, phase: Phase, icon: &str, title: &str, hint: &str) {
        self.phase = phase;
        self.icon = icon.into();
        self.title = title.into();
        self.hint = hint.into();
        self.publish(h);
    }

    /// A phase that ends by itself after `ms`
    fn timed(&mut self, h: &mut Host, ms: u64) {
        self.gen += 1;
        util::later(h.sender("Voice"), ms, Box::new(PhaseEnd(self.gen)));
    }

    fn idle(&mut self, h: &mut Host) {
        self.gen += 1;
        self.tap = None;
        self.pending = None;
        self.phase = Phase::Idle;
        self.heard.clear();
        self.title.clear();
        self.hint.clear();
        self.publish(h);
    }

    /// A short answer in the card, then it goes
    pub fn say(&mut self, h: &mut Host, icon: &str, title: &str, hint: &str, ms: u64) {
        self.tap = None;
        self.pending = None;
        self.set(h, Phase::Said, icon, title, hint);
        self.timed(h, ms);
    }

    fn tick(&self, h: &mut Host, on: bool) {
        if h.cfg()["dictation"]["sounds"].as_bool().unwrap_or(true) {
            h.ask("sound", json!([if on { "recording" } else { "recordingOff" }]));
        }
    }

    // ── Listening ──────────────────────────────────────────────────────

    pub fn pressed(&mut self, h: &mut Host) {
        match self.phase {
            Phase::Listening => return self.stop(h),
            Phase::Hearing => return,
            // (a new command: the one waiting for Undo goes ahead first)
            Phase::Pending => self.commit(h),
            Phase::Idle | Phase::Confirm | Phase::Said => {}
        }
        self.pressed_at = tessera_core::util::now_ms();
        self.start(h, "toggle");
    }

    pub fn released(&mut self, h: &mut Host) {
        if self.pressed_at == 0 {
            return;
        }
        let held = tessera_core::util::now_ms() - self.pressed_at;
        self.pressed_at = 0;
        if held >= HOLD_MS && self.phase == Phase::Listening {
            self.stop(h);
        } else if self.phase == Phase::Listening {
            self.publish(h); // ("Press again to stop")
        }
    }

    /// Start listening (mode: toggle, or wake: it stops when you do)
    pub fn start(&mut self, h: &mut Host, mode: &'static str) {
        if matches!(self.phase, Phase::Listening | Phase::Hearing) || self.rec_pid.is_some() || self.tr_pid.is_some() || h.state("locked").as_bool().unwrap_or(false) {
            return;
        }
        let dict = h.state("dictation").clone();
        if !dict["stage"].as_str().unwrap_or("").is_empty() {
            self.pressed_at = 0;
            return; // (dictation has the microphone)
        }
        if !dict["ready"].as_bool().unwrap_or(false) {
            h.ask("dictation.refresh", json!([]));
            util::island_post(
                h,
                json!({"kind": "custom", "icon": "microphone-slash", "title": "Voice commands aren't set up",
                    "subtitle": if !dict["hasBinary"].as_bool().unwrap_or(false) { "Install speech recognition in Settings" } else { "Download a speech model in Settings" },
                    "color": "secondary", "action": "Open settings", "onAction": {"call": "panels.openSettings", "args": ["shortcuts", "Dictation"]}}),
                6000,
            );
            self.pressed_at = 0;
            return;
        }
        if super::dictation::mic_muted(h) {
            util::island_post(h, json!({"kind": "custom", "icon": "microphone-slash", "title": "Your microphone is muted", "subtitle": "Unmute it to give a voice command", "color": "secondary", "action": "Unmute", "onAction": {"call": "audio.toggleMic", "args": []}}), 5000);
            self.pressed_at = 0;
            return;
        }
        // (you start to talk: anything read aloud stops at once; and the
        // voice is loaded ahead, for the answer: tts.rs)
        h.ask("tts.stop", json!(["talk"]));
        h.ask("tts.warm", json!([]));
        // (a question asked: what's said now may be its answer)
        self.awaiting = if self.phase == Phase::Confirm { self.pending.take() } else { None };
        self.pending = None;
        self.wake = None; // (the wake word's listening lets go of the microphone)
        self.wav = format!("{}/tessera/voice-{}.wav", util::runtime(), tessera_core::util::now_ms());
        let Ok(mut child) = super::dictation::record(&self.wav) else {
            return self.say(h, "microphone-slash", "Couldn't use the microphone", "Check the input in Settings → Sound", SAID_MS);
        };
        self.rec_pid = Some(child.id() as i32);
        let (send, file) = (h.sender("Voice"), self.wav.clone());
        std::thread::spawn(move || {
            let _ = child.wait();
            send(Box::new(RecorderExit(file)));
        });
        self.mode = mode;
        self.session += 1;
        self.started_at = tessera_core::util::now_ms();
        self.heard.clear();
        self.set(h, Phase::Listening, "microphone", "", if self.awaiting.is_some() { "Say yes or no" } else if mode == "wake" { "Listening · Esc to cancel" } else if mode == "follow" { "Listening for a follow-up · Esc to stop" } else { "Say what to do" });
        // (the levels go straight to the menu bar's card, as dictation's do;
        // with the wake word nothing is held, so the end of speech stops it)
        let tx = h.st.tx.clone();
        let send = h.sender("Voice");
        let session = self.session;
        let endpoint = Mutex::new(Endpoint::default());
        let ended = AtomicBool::new(mode != "wake" && mode != "follow");
        let level_to = move |l: f32| {
            let _ = tx.send(tessera_core::Msg::Part("menubar", Box::new(json!({"dictation": {"level": l}}))));
            if !ended.load(Ordering::Relaxed) {
                if let Some(spoke) = endpoint.lock().ok().and_then(|mut e| e.feed(l).then(|| e.spoke())) {
                    ended.store(true, Ordering::Relaxed);
                    send(Box::new(SpeechEnd(session, spoke)));
                }
            }
        };
        self.tap = Some(Tap::spawn(self.wav.clone(), level_to));
        self.tick(h, true);
        self.gen += 1;
        util::later(h.sender("Voice"), MAX_SECONDS * 1000, Box::new(Limit(self.gen)));
    }

    /// Done speaking: hear it
    pub fn stop(&mut self, h: &mut Host) {
        if self.phase != Phase::Listening {
            return;
        }
        self.gen += 1;
        self.tap = None;
        self.tick(h, false);
        let short = tessera_core::util::now_ms() - self.started_at < 400 || self.rec_pid.is_none();
        if let Some(p) = self.rec_pid {
            unsafe { libc::kill(p, libc::SIGINT) };
        }
        if short {
            return self.idle(h); // (too short to hold any words: dropped quietly)
        }
        self.set(h, Phase::Hearing, "waveform", "", "Listening to what you said…");
    }

    /// Stop whatever it's doing; nothing happens
    pub fn cancel(&mut self, h: &mut Host) {
        if self.phase == Phase::Idle {
            return;
        }
        if let Some(p) = self.rec_pid {
            self.cancelled = true;
            unsafe { libc::kill(p, libc::SIGINT) };
        } else if let Some(p) = self.tr_pid {
            self.cancelled = true;
            unsafe { libc::kill(p, libc::SIGTERM) };
        }
        self.awaiting = None;
        self.pressed_at = 0;
        self.idle(h);
    }

    fn recorder_exited(&mut self, h: &mut Host, file: String) {
        self.rec_pid = None;
        self.tap = None;
        if self.cancelled || self.phase != Phase::Hearing {
            self.cancelled = false;
            util::detached(&["rm", "-f", &file]);
            if self.phase == Phase::Listening {
                self.pressed_at = 0;
                self.say(h, "microphone-slash", "Couldn't use the microphone", "Check the input in Settings → Sound", SAID_MS);
            }
            return;
        }
        let d = h.state("dictation").clone();
        let model = d["model"].as_str().unwrap_or("base").to_string();
        let lang = d["language"].as_str().filter(|s| !s.is_empty()).unwrap_or("auto").to_string();
        let child = Command::new("python3").args(["-I", &util::script("dictate.py"), "transcribe", &file, &model, &lang]).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn();
        let Ok(child) = child else {
            util::detached(&["rm", "-f", &file]);
            return self.say(h, "microphone-slash", "Voice commands didn't work", "Try again", SAID_MS);
        };
        self.tr_pid = Some(child.id() as i32);
        let send = h.sender("Voice");
        std::thread::spawn(move || {
            let out = child.wait_with_output().map(|o| String::from_utf8_lossy(&o.stdout).into_owned()).unwrap_or_default();
            // (dictate.py removes the recording once read; again in case it couldn't)
            let _ = std::fs::remove_file(&file);
            send(Box::new(Transcribed(out)));
        });
    }

    fn transcribed(&mut self, h: &mut Host, out: String) {
        self.tr_pid = None;
        if self.cancelled {
            self.cancelled = false;
            return;
        }
        if self.phase != Phase::Hearing {
            return;
        }
        let r: Value = serde_json::from_str(&out).unwrap_or_default();
        let text = r["text"].as_str().unwrap_or("").trim().to_string();
        if !r["ok"].as_bool().unwrap_or(false) {
            let why = r["error"].as_str().filter(|s| !s.is_empty()).unwrap_or("Try again").to_string();
            return self.say(h, "microphone-slash", "Voice commands didn't work", &why, SAID_MS);
        }
        if text.is_empty() {
            return self.say(h, "microphone", "Didn't catch that", "Speak a little closer to the microphone", SAID_MS);
        }
        self.heard = text.clone();
        self.handle_text(h, &text);
    }

    // ── Words → an action ───────────────────────────────────────────────

    /// Words heard (or typed): an answer to a question, the rules, else the assistant
    pub fn handle_text(&mut self, h: &mut Host, text: &str) {
        if self.heard.is_empty() {
            self.heard = text.to_string();
        }
        if let Some(a) = self.awaiting.take() {
            match intent::yes_no(text) {
                Some(true) => {
                    self.pending = Some(a);
                    return self.commit(h);
                }
                Some(false) => return self.say(h, "x", "Cancelled", "", 1500),
                None => {} // (something else: a new command)
            }
        }
        match intent::parse(text) {
            Some(a) => match voice_exec::resolve(h, &a) {
                Ok(a) => self.propose(h, a),
                // (an app it doesn't know: maybe it wasn't an app; the assistant may know)
                Err(name) => {
                    if self.ai_on(h) {
                        self.to_assistant(h, text)
                    } else {
                        self.say(h, "question", &format!("Couldn't find {name}"), "", SAID_MS)
                    }
                }
            },
            None if self.ai_on(h) => self.to_assistant(h, text),
            None => self.say(h, "question", "I can't do that yet", "Turn on the assistant for voice commands in Settings", SAID_MS),
        }
    }

    /// What the rules don't know goes to the assistant (it opens in the
    /// island with what you said; this card goes)
    fn to_assistant(&mut self, h: &mut Host, text: &str) {
        h.ask("assistant.heard", json!([text]));
        self.idle(h);
    }

    fn ai_on(&self, h: &Host) -> bool {
        h.cfg()["voice"]["ai"].as_bool().unwrap_or(true)
    }

    /// An action from anywhere (checked already): the policy says how it goes
    pub fn propose(&mut self, h: &mut Host, a: Action) {
        let what = intent::describe(&a);
        if intent::needs_confirm(&a) {
            self.pending = Some(a);
            self.set(h, Phase::Confirm, "question", &format!("{}?", intent::sentence(&what)), "Click Yes, or press the key and say yes");
            self.timed(h, ASK_MS);
        } else {
            self.pending = Some(a);
            self.set(h, Phase::Pending, "check", &format!("I'll {what}"), "Undo to stop it");
            self.timed(h, UNDO_MS);
        }
    }

    /// Do the action waiting
    fn commit(&mut self, h: &mut Host) {
        let Some(a) = self.pending.take() else { return };
        self.awaiting = None;
        if matches!(a, Action::Screenshot { .. }) {
            // (after the island has gone, so it isn't in the picture)
            self.idle(h);
            util::later(h.sender("Voice"), 450, Box::new(Later(a)));
            return;
        }
        match voice_exec::run(h, &a) {
            Ok(()) => self.idle(h),
            Err(e) => self.say(h, "warning", &e, "", SAID_MS),
        }
    }

    /// A JSON action from elsewhere (`voice.run`): checked, then the same policy
    pub fn run_json(&mut self, h: &mut Host, v: &Value) -> Result<(), String> {
        match intent::from_json(v) {
            Ok(a) => match voice_exec::resolve(h, &a) {
                Ok(a) => {
                    self.propose(h, a);
                    Ok(())
                }
                Err(name) => Err(format!("Couldn't find {name}")),
            },
            Err(Reject::Nothing) => Err("Nothing to do".into()),
            Err(Reject::Bad(why)) => Err(why),
        }
    }

    // ── The wake word ───────────────────────────────────────────────────

    fn follow_wake(&mut self, h: &mut Host) {
        let d = h.state("dictation");
        let want = h.cfg()["voice"]["wakeWord"].as_bool().unwrap_or(false)
            && d["ready"].as_bool().unwrap_or(false)
            && d["stage"].as_str().unwrap_or("").is_empty()
            && self.phase == Phase::Idle
            && self.rec_pid.is_none()
            && self.tr_pid.is_none()
            && !self.locked;
        if want == self.wake.is_some() {
            return;
        }
        if !want {
            self.wake = None;
            return;
        }
        let model = if d["info"]["models"]["tiny"].as_bool().unwrap_or(false) { "tiny".to_string() } else { d["model"].as_str().unwrap_or("base").to_string() };
        let send = h.sender("Voice");
        self.wake = Some(Wake::spawn(util::script("dictate.py"), model, move |rest| send(Box::new(WakeHeard(rest)))));
    }

    fn wake_heard(&mut self, h: &mut Host, rest: String) {
        self.wake = None;
        if self.phase != Phase::Idle {
            return;
        }
        if rest.trim().is_empty() {
            return self.start(h, "wake");
        }
        self.session += 1;
        self.heard = rest.clone();
        self.mode = "wake";
        self.handle_text(h, &rest);
    }
}

impl Service for VoiceSvc {
    fn name(&self) -> &'static str {
        "Voice"
    }
    fn calls(&self) -> &'static [&'static str] {
        &["voice"]
    }
    fn ipc_targets(&self) -> &'static [&'static str] {
        &["voice"]
    }
    fn start(&mut self, h: &mut Host) {
        h.st.shell.want("apps");
        self.publish(h);
    }
    /// The screen locked: it stops; the wake word follows its setting
    fn settled(&mut self, h: &mut Host) {
        let locked = h.state("locked").as_bool().unwrap_or(false);
        if locked != self.locked {
            self.locked = locked;
            if locked {
                self.cancel(h);
            }
        }
        self.follow_wake(h);
    }
    fn call(&mut self, h: &mut Host, call: &str, args: &Value) {
        let f = call.split_once('.').map(|x| x.1).unwrap_or("");
        match f {
            // (JSON in, not strings: an action, or words)
            "run" => {
                let v = match &args[0] {
                    Value::String(s) => serde_json::from_str(s).unwrap_or(Value::Null),
                    v => v.clone(),
                };
                if let Err(e) = self.run_json(h, &v) {
                    self.say(h, "question", &e, "", SAID_MS);
                }
            }
            _ => {
                let a: Vec<String> = args.as_array().map(|l| l.iter().map(|v| v.as_str().map(String::from).unwrap_or_else(|| v.to_string())).collect()).unwrap_or_default();
                self.ipc(h, "voice", f, &a);
            }
        }
    }
    fn ipc(&mut self, h: &mut Host, _target: &str, func: &str, args: &[String]) -> Option<String> {
        let arg = |i: usize| args.get(i).cloned().unwrap_or_default();
        match func {
            "pressed" => self.pressed(h),
            "released" => self.released(h),
            "start" => self.start(h, "toggle"),
            // Conversation mode (tts.rs): after a spoken answer, a moment's
            // listening for a follow-up; nothing said, it ends quietly
            "follow" => {
                if self.phase == Phase::Idle {
                    self.start(h, "follow");
                }
            }
            "stop" => self.stop(h),
            "cancel" => self.cancel(h),
            "escape" => {
                if self.phase != Phase::Idle && self.phase != Phase::Said {
                    self.cancel(h);
                }
            }
            "undo" => {
                if self.phase == Phase::Pending {
                    self.say(h, "arrow-counter-clockwise", "Undone", "", 1200);
                }
            }
            "now" => {
                if self.phase == Phase::Pending {
                    self.commit(h);
                }
            }
            "confirm" => {
                if self.phase == Phase::Confirm {
                    if arg(0) == "false" {
                        self.say(h, "x", "Cancelled", "", 1500);
                    } else {
                        self.commit(h);
                    }
                }
            }
            "text" => {
                let t = arg(0);
                if !t.trim().is_empty() && !matches!(self.phase, Phase::Listening | Phase::Hearing) {
                    self.session += 1;
                    self.heard = t.trim().to_string();
                    self.mode = "toggle";
                    self.handle_text(h, &t);
                }
            }
            "run" => {
                let v: Value = serde_json::from_str(&arg(0)).unwrap_or(Value::Null);
                if let Err(e) = self.run_json(h, &v) {
                    self.say(h, "question", &e, "", SAID_MS);
                    return Some(e);
                }
            }
            "say" => {
                let ms = arg(2).parse::<u64>().unwrap_or(SAID_MS).clamp(500, 30_000);
                self.say(h, "sparkle", &arg(0), &arg(1), ms);
            }
            "status" => return Some(json!({"phase": self.phase.name(), "heard": self.heard, "title": self.title, "wakeWord": self.wake.is_some()}).to_string()),
            _ => {}
        }
        None
    }
    fn message(&mut self, h: &mut Host, msg: Box<dyn std::any::Any + Send>) {
        let msg = match msg.downcast::<RecorderExit>() {
            Ok(r) => return self.recorder_exited(h, r.0),
            Err(m) => m,
        };
        let msg = match msg.downcast::<Transcribed>() {
            Ok(t) => return self.transcribed(h, t.0),
            Err(m) => m,
        };
        let msg = match msg.downcast::<Limit>() {
            Ok(l) => {
                if l.0 == self.gen {
                    self.stop(h);
                }
                return;
            }
            Err(m) => m,
        };
        let msg = match msg.downcast::<SpeechEnd>() {
            Ok(s) => {
                if s.0 == self.session && self.phase == Phase::Listening {
                    // (a follow-up listened for, and nothing said: over, quietly)
                    if !s.1 && self.mode == "follow" {
                        return self.cancel(h);
                    }
                    self.stop(h);
                }
                return;
            }
            Err(m) => m,
        };
        let msg = match msg.downcast::<PhaseEnd>() {
            Ok(p) => {
                if p.0 != self.gen {
                    return;
                }
                match self.phase {
                    Phase::Pending => self.commit(h),
                    Phase::Confirm | Phase::Said => {
                        self.awaiting = None;
                        self.idle(h)
                    }
                    _ => {}
                }
                return;
            }
            Err(m) => m,
        };
        let msg = match msg.downcast::<WakeHeard>() {
            Ok(w) => return self.wake_heard(h, w.0),
            Err(m) => m,
        };
        if let Ok(l) = msg.downcast::<Later>() {
            if let Err(e) = voice_exec::run(h, &l.0) {
                self.say(h, "warning", &e, "", SAID_MS);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn phases_as_the_card_shows_them() {
        assert_eq!(Phase::Listening.stage(), "listening");
        assert_eq!(Phase::Hearing.stage(), "writing");
        for p in [Phase::Pending, Phase::Confirm, Phase::Said] {
            assert_eq!(p.stage(), "done");
        }
        assert_eq!(Phase::Idle.stage(), "");
    }


}
