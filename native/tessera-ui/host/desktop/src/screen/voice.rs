//! Voice commands: tap Super+J (or the assistant's mic button) and say what
//! to do ("open Firefox", "go to space 3", "set a timer for 10 minutes",
//! "what's on my screen"); it stops by itself about a second after you stop
//! talking. Held, the key is push-to-talk. Or say "Hey Tessera". How the key
//! works is the talk mode (`voice.talkMode`, Settings → AI & Sidebar →
//! Voice: tap | hold | wake; core services::talk has the rules).
//!
//! What's said is turned into text on this computer. With a recognizer
//! downloaded (voice_stt.rs: Parakeet or Moonshine in sherpa-onnx, Silero's
//! voice detection for the end of speech, the words shown as you speak),
//! that's the one; else dictation's own recorder and whisper.cpp model, as
//! before (dictation.rs `record`, assets/scripts/dictate.py). Then:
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
//! Cues (voice2, 28 Nov): a soft chime as the mic goes live and another as
//! it stops (`voice.chimes`; never with the shell's sounds off or a Focus
//! on); the voice's level 20 times a second (`{"voiceLevel"}` to the menu
//! bar and Spotlight: the island's wave, the edge light, the orb), the words
//! so far (`{"voicePartial"}`, and `partial` in the state). Pressing the key
//! or saying the wake word while an answer is read aloud stops it and
//! listens (barge-in).
//!
//! The island shows it with dictation's live activity (island_live.rs and
//! the menu bar read this service's state, `voice`): the listening wave,
//! then the words as recognised, then "I'll <action>" with Undo, or the
//! question with Yes. The state's `phase` says listening | hearing |
//! pending (Undo) | confirm (Yes) | said (a short answer); its `stage` is the dictation card's
//! (listening | writing | done); `listening`, `partial`, `talkMode`, `held`
//! and `engine` are for the assistant's views (EVENTS.md "Voice").
//!
//! Calls and IPC (`voice`), for the keys and for others (the island assistant):
//!   pressed | released | escape     the shortcut, and Esc
//!   mic                             the mic button (listens; again: stops)
//!   start | stop | cancel           listening, by hand
//!   undo | now | confirm            the card's buttons (confirm [true|false])
//!   text [words]                    words typed or heard elsewhere: the same rules, the assistant, policy
//!   run [action json]               an action from elsewhere: checked, then the same policy
//!   say [title, detail, ms]         a short answer in the card
//!   sttInstall | sttDownload [id] | sttRemove [id] | sttRefresh   the recognizer (Settings)

use super::dictation_live::Tap;
use super::util;
use super::voice_exec;
use super::voice_intent::{self as intent, Action, Reject};
use super::voice_stt::{Stt, SttMsg};
use super::voice_wake::Wake;
use serde_json::{json, Value};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use tessera_core::host::{Host, Service};
use tessera_core::services::talk::{self, Act, Endpoint, Talk, Why};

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
/// The old recognizer's endpointing: a level this high is speech
const OLD_SPEECH: f32 = 0.18;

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

/// Who turns this listening into words
#[derive(Clone, Copy, Debug, PartialEq)]
enum Engine {
    /// the recognizer worker (voice_stt.rs)
    Stt,
    /// dictation's recorder and whisper.cpp
    Whisper,
}

// Messages from its threads and timers
struct RecorderExit(String);
struct Transcribed(String);
struct Limit(u64);
/// the microphone turned out to be muted (for that session)
struct Muted(u64);
/// a phase's time is up (for that turn of `gen`)
struct PhaseEnd(u64);
/// the old recorder's levels heard the speech end (and whether anything was said)
struct SpeechEnd(u64, bool);
struct WakeHeard(String);
/// The wake word's worker may start again (it had ended too soon)
struct WakeAgain;
/// a screenshot after the island has gone
struct Later(Action);

pub struct VoiceSvc {
    phase: Phase,
    session: u64,
    started_at: i64,
    /// toggle | hold | wake | follow (the card's hints)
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
    // ── voice2 ──
    talk: Talk,
    stt: Stt,
    engine: Engine,
    /// this listening's number for the worker, and its endpointer
    listen_id: u64,
    endpoint: Endpoint,
    /// the words so far
    partial: String,
    /// the worker spots the wake word
    spotting: bool,
    stopped_at: Option<std::time::Instant>,
}

impl Default for VoiceSvc {
    fn default() -> Self {
        Self::new()
    }
}

fn say_muted(h: &mut Host) {
    util::island_post(h, json!({"kind": "custom", "icon": "microphone-slash", "title": "Your microphone is muted", "subtitle": "Unmute it to give a voice command", "color": "secondary", "action": "Unmute", "onAction": {"call": "audio.toggleMic", "args": []}}), 5000);
}

/// The parts that show the voice: the island's (menu bar) and the centre's (Spotlight)
fn tell_parts(h: &Host, v: Value) {
    for part in ["menubar", "spotlight"] {
        let _ = h.st.tx.send(tessera_core::Msg::Part(part, Box::new(v.clone())));
    }
}

impl VoiceSvc {
    pub fn new() -> Self {
        Self {
            phase: Phase::Idle,
            session: 0,
            started_at: 0,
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
            talk: Talk::default(),
            stt: Stt::default(),
            engine: Engine::Whisper,
            listen_id: 0,
            endpoint: Endpoint::default(),
            partial: String::new(),
            spotting: false,
            stopped_at: None,
        }
    }

    fn publish(&self, h: &mut Host) {
        let listening = self.phase == Phase::Listening;
        let talk_mode = talk::mode(h.cfg()).word();
        let engine = match self.engine {
            Engine::Stt => self.stt.usable(h.cfg()).unwrap_or("whisper"),
            Engine::Whisper => "whisper",
        };
        let recognizer = self.stt.state(h.cfg());
        h.set_state(
            "voice",
            json!({
                "stage": self.phase.stage(), "phase": self.phase.name(), "voice": true,
                "session": SESSION_BASE + self.session, "startedAt": self.started_at, "maxSeconds": MAX_SECONDS,
                "mode": if listening && self.talk.held() { "hold" } else { self.mode },
                "typed": self.heard, "title": self.title, "status": self.hint, "hint": self.hint, "icon": self.icon,
                "pending": self.pending.as_ref().or(self.awaiting.as_ref()).map(intent::to_json),
                "wakeWord": self.wake.is_some() || self.spotting,
                "listening": listening, "partial": if listening { self.partial.as_str() } else { "" },
                "talkMode": talk_mode, "held": self.talk.held(), "engine": engine, "recognizer": recognizer,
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
        self.talk.ended();
        self.heard.clear();
        self.title.clear();
        self.hint.clear();
        self.clear_partial(h);
        self.publish(h);
    }

    /// A short answer in the card, then it goes
    pub fn say(&mut self, h: &mut Host, icon: &str, title: &str, hint: &str, ms: u64) {
        self.tap = None;
        self.pending = None;
        self.talk.ended();
        self.set(h, Phase::Said, icon, title, hint);
        self.timed(h, ms);
    }

    /// The soft chime as the mic goes live (`on`) or stops
    fn chime(&self, h: &mut Host, on: bool) {
        let focus = h.state("focus.on").as_bool().unwrap_or(false);
        if talk::chimes_on(h.cfg(), focus) {
            h.ask("sound", json!([if on { "listenStart" } else { "listenStop" }]));
        }
    }

    fn clear_partial(&mut self, h: &mut Host) {
        if !self.partial.is_empty() {
            self.partial.clear();
            tell_parts(h, json!({"voicePartial": ""}));
            h.ask("assistant.partial", json!([""]));
        }
    }

    // ── The keys, the mic button, the wake word ─────────────────────────

    /// What the talk rules say: done
    fn apply(&mut self, h: &mut Host, act: Act) {
        match act {
            Act::Listen { why, .. } => {
                self.start(h, why);
                if self.phase != Phase::Listening {
                    self.talk.ended();
                }
            }
            Act::Stop => self.stop(h),
            Act::Drop => self.cancel(h),
            Act::Hint(words) => {
                self.cancel(h);
                self.say(h, "microphone", &tessera_core::mainkey::worded(words), "Or choose Tap to talk in Settings → AI & Sidebar → Voice", SAID_MS);
            }
            Act::Nothing => self.publish(h),
        }
    }

    /// (the rules' idea of listening follows what's really happening)
    fn sync(&mut self) {
        if self.phase != Phase::Listening && self.talk.listening {
            self.talk.ended();
        }
    }

    /// Before a new listening: a question waiting for Undo goes ahead first;
    /// none while the words are being worked out
    fn ready_for_new(&mut self, h: &mut Host) -> bool {
        match self.phase {
            Phase::Hearing => false,
            Phase::Pending => {
                self.commit(h);
                true
            }
            _ => true,
        }
    }

    pub fn pressed(&mut self, h: &mut Host) {
        self.sync();
        if self.phase != Phase::Listening && !self.ready_for_new(h) {
            return;
        }
        let act = self.talk.press(talk::mode(h.cfg()), tessera_core::util::now_ms());
        self.apply(h, act);
    }

    pub fn released(&mut self, h: &mut Host) {
        self.sync();
        let act = self.talk.release(talk::mode(h.cfg()), tessera_core::util::now_ms());
        self.apply(h, act);
    }

    /// The assistant's mic button
    pub fn mic(&mut self, h: &mut Host) {
        self.sync();
        if self.phase != Phase::Listening && !self.ready_for_new(h) {
            return;
        }
        let act = self.talk.mic();
        self.apply(h, act);
    }

    // ── Listening ──────────────────────────────────────────────────────

    /// Start listening (by the key, the mic button, the wake word, or a follow-up)
    fn start(&mut self, h: &mut Host, why: Why) {
        if matches!(self.phase, Phase::Listening | Phase::Hearing) || self.rec_pid.is_some() || self.tr_pid.is_some() || h.state("locked").as_bool().unwrap_or(false) {
            return;
        }
        let dict = h.state("dictation").clone();
        if !dict["stage"].as_str().unwrap_or("").is_empty() {
            return; // (dictation has the microphone)
        }
        let recognizer = self.stt.usable(h.cfg());
        if recognizer.is_none() && !dict["ready"].as_bool().unwrap_or(false) {
            h.ask("dictation.refresh", json!([]));
            self.stt.refresh(h);
            util::island_post(
                h,
                json!({"kind": "custom", "icon": "microphone-slash", "title": "Voice isn't set up",
                    "subtitle": "Download speech recognition in Settings", "color": "secondary",
                    "action": "Open settings", "onAction": {"call": "panels.openSettings", "args": ["ai/voice", ""]}}),
                6000,
            );
            return;
        }
        let muted = super::dictation::mic_muted(h);
        if muted == Some(true) {
            say_muted(h);
            return;
        }
        // (you start to talk: anything read aloud stops at once (barge-in);
        // and the voice is loaded ahead, for the answer: tts.rs)
        h.ask("tts.stop", json!(["talk"]));
        h.ask("tts.warm", json!([]));
        // (a question asked: what's said now may be its answer)
        self.awaiting = if self.phase == Phase::Confirm { self.pending.take() } else { None };
        self.pending = None;
        self.wake = None; // (the old wake word's listening lets go of the microphone)
        let mode: &'static str = match why {
            Why::Wake => "wake",
            Why::Follow => "follow",
            Why::Key | Why::Mic => "toggle",
        };
        if let Some(model) = recognizer {
            self.listen_id += 1;
            if !self.stt.send(h, json!({"listen": self.listen_id, "model": model, "partials": true, "wake": why == Why::Wake})) {
                return self.say(h, "microphone-slash", "Voice commands didn't work", "Set up speech recognition again in Settings", SAID_MS);
            }
            self.engine = Engine::Stt;
            self.endpoint = Endpoint::new(if why == Why::Follow { Endpoint::FOLLOW_NOTHING_MS } else { Endpoint::NOTHING_MS });
        } else {
            self.engine = Engine::Whisper;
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
        }
        self.mode = mode;
        self.session += 1;
        self.started_at = tessera_core::util::now_ms();
        self.heard.clear();
        self.partial.clear();
        let hint = if self.awaiting.is_some() {
            "Say yes or no"
        } else if why == Why::Follow {
            "Listening for a follow-up · Esc to stop"
        } else if self.talk.auto_stop {
            "Listening · it stops when you do"
        } else {
            "Listening · let go when you're done"
        };
        self.set(h, Phase::Listening, "microphone", "", hint);
        if self.engine == Engine::Whisper {
            // (the levels go straight to the menu bar's card and Spotlight;
            // the end of speech by the level, as before)
            let tx = h.st.tx.clone();
            let send = h.sender("Voice");
            let session = self.session;
            let endpoint = Mutex::new(Endpoint::new(if why == Why::Follow { Endpoint::FOLLOW_NOTHING_MS } else { Endpoint::NOTHING_MS }));
            let ended = AtomicBool::new(false);
            let level_to = move |l: f32| {
                for part in ["menubar", "spotlight"] {
                    let _ = tx.send(tessera_core::Msg::Part(part, Box::new(json!({"voiceLevel": l}))));
                }
                if !ended.load(Ordering::Relaxed) {
                    if let Some(spoke) = endpoint.lock().ok().and_then(|mut e| e.feed(l >= OLD_SPEECH)) {
                        ended.store(true, Ordering::Relaxed);
                        send(Box::new(SpeechEnd(session, spoke)));
                    }
                }
            };
            self.tap = Some(Tap::spawn(self.wav.clone(), level_to));
        }
        self.chime(h, true);
        self.gen += 1;
        util::later(h.sender("Voice"), MAX_SECONDS * 1000, Box::new(Limit(self.gen)));
        if muted.is_none() {
            let (send, session) = (h.sender("Voice"), self.session);
            super::dictation::ask_muted(move || send(Box::new(Muted(session))));
        }
    }

    /// Done speaking: hear it
    pub fn stop(&mut self, h: &mut Host) {
        if self.phase != Phase::Listening {
            return;
        }
        self.gen += 1;
        self.tap = None;
        self.talk.ended();
        self.chime(h, false);
        tell_parts(h, json!({"voiceLevel": 0.0}));
        if self.engine == Engine::Stt {
            // (too short to hold any words, nothing said: dropped quietly)
            if tessera_core::util::now_ms() - self.started_at < 400 && !self.endpoint.spoke() {
                self.stt.tell(json!({"cancel": self.listen_id}));
                return self.idle(h);
            }
            self.stt.tell(json!({"stop": self.listen_id}));
            self.stopped_at = Some(std::time::Instant::now());
            return self.set(h, Phase::Hearing, "waveform", "", "Listening to what you said…");
        }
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
        if self.phase == Phase::Listening {
            self.chime(h, false);
            tell_parts(h, json!({"voiceLevel": 0.0}));
        }
        if matches!(self.phase, Phase::Listening | Phase::Hearing) && self.engine == Engine::Stt {
            self.stt.tell(json!({"cancel": self.listen_id}));
        }
        if let Some(p) = self.rec_pid {
            self.cancelled = true;
            unsafe { libc::kill(p, libc::SIGINT) };
        } else if let Some(p) = self.tr_pid {
            self.cancelled = true;
            unsafe { libc::kill(p, libc::SIGTERM) };
        }
        self.awaiting = None;
        self.idle(h);
    }

    fn recorder_exited(&mut self, h: &mut Host, file: String) {
        self.rec_pid = None;
        self.tap = None;
        if self.cancelled || self.phase != Phase::Hearing {
            self.cancelled = false;
            util::detached(&["rm", "-f", &file]);
            if self.phase == Phase::Listening {
                self.say(h, "microphone-slash", "Couldn't use the microphone", "Check the input in Settings → Sound", SAID_MS);
            }
            return;
        }
        let d = h.state("dictation").clone();
        let model = d["model"].as_str().unwrap_or("tinyasr").to_string();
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
        if !r["ok"].as_bool().unwrap_or(false) {
            let why = r["error"].as_str().filter(|s| !s.is_empty()).unwrap_or("Try again").to_string();
            return self.say(h, "microphone-slash", "Voice commands didn't work", &why, SAID_MS);
        }
        let text = r["text"].as_str().unwrap_or("").trim().to_string();
        self.got_words(h, text);
    }

    /// The final words (either recognizer)
    fn got_words(&mut self, h: &mut Host, text: String) {
        self.clear_partial(h);
        if text.is_empty() {
            return self.say(h, "microphone", "Didn't catch that", "Speak a little closer to the microphone", SAID_MS);
        }
        self.heard = text.clone();
        self.handle_text(h, &text);
    }

    // ── The recognizer's lines ──────────────────────────────────────────

    fn stt_line(&mut self, h: &mut Host, v: Value) {
        if let Some(w) = v["wake"].as_str() {
            eprintln!("tessera-ui: voice: wake word heard ({w})");
            self.sync();
            if matches!(self.phase, Phase::Idle | Phase::Said | Phase::Confirm) {
                let act = self.talk.wake(talk::mode(h.cfg()));
                self.apply(h, act);
            }
            return;
        }
        if let Some(m) = v["ready"].as_str() {
            eprintln!("tessera-ui: voice: recognizer {m} loaded in {} ms", v["ms"].as_u64().unwrap_or(0));
            return;
        }
        let id = v["id"].as_u64().unwrap_or(0);
        if id != self.listen_id || self.engine != Engine::Stt {
            return;
        }
        if let Some(e) = v["error"].as_str() {
            eprintln!("tessera-ui: voice: recognizer: {e}");
            if matches!(self.phase, Phase::Listening | Phase::Hearing) {
                if self.phase == Phase::Listening {
                    self.chime(h, false);
                }
                self.say(h, "microphone-slash", "Voice commands didn't work", "Check the microphone, or set up speech recognition again in Settings", SAID_MS);
            }
            return;
        }
        if let Some(l) = v["l"].as_f64() {
            if self.phase != Phase::Listening {
                return;
            }
            tell_parts(h, json!({"voiceLevel": l}));
            if let Some(spoke) = self.endpoint.feed(v["v"].as_i64() == Some(1)) {
                let act = self.talk.speech_end(spoke);
                self.apply(h, act);
            }
            return;
        }
        if let Some(p) = v["partial"].as_str() {
            if self.phase == Phase::Listening && p != self.partial {
                self.partial = p.to_string();
                self.heard = self.partial.clone();
                tell_parts(h, json!({"voicePartial": self.partial}));
                // (the chat's composer shows them, lighter until final: chat-ui's `assistant.partial`)
                h.ask("assistant.partial", json!([self.partial]));
                self.publish(h);
            }
            return;
        }
        if let Some(t) = v["final"].as_str() {
            if self.phase != Phase::Hearing {
                return;
            }
            eprintln!(
                "tessera-ui: voice: words {} ms after the stop ({} ms to decode {} ms of speech)",
                self.stopped_at.map_or(0, |t| t.elapsed().as_millis()),
                v["ms"].as_u64().unwrap_or(0),
                v["audio_ms"].as_u64().unwrap_or(0)
            );
            self.got_words(h, t.trim().to_string());
        }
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

    /// The wake word listens while the talk mode is `wake`: the recognizer's
    /// spotter when it's downloaded (it keeps listening while the answer is
    /// spoken, for barge-in), else dictation's whisper.cpp as before
    fn follow_wake(&mut self, h: &mut Host) {
        let d = h.state("dictation").clone();
        let wake_mode = talk::mode(h.cfg()) == talk::Mode::Wake && !self.locked && d["stage"].as_str().unwrap_or("").is_empty();
        if talk::mode(h.cfg()) != talk::Mode::Wake {
            self.stt.rested();
        }
        let spot = wake_mode && self.stt.spots(h.cfg());
        // (its worker ended as soon as it started: WakeAgain comes back here)
        if spot && !self.spotting && self.stt.resting() {
            return;
        }
        if spot != self.spotting {
            self.spotting = spot;
            if spot {
                self.stt.send(h, json!({"spot": true}));
            } else {
                self.stt.tell(json!({"spot": false}));
            }
            eprintln!("tessera-ui: voice: wake word spotter {}", if spot { "on" } else { "off" });
            self.publish(h);
        }
        let want = wake_mode && !spot && d["ready"].as_bool().unwrap_or(false) && self.phase == Phase::Idle && self.rec_pid.is_none() && self.tr_pid.is_none();
        if want == self.wake.is_some() {
            return;
        }
        if !want {
            self.wake = None;
            return;
        }
        // (the phrase is English: a Whisper model hears it when TinyASR has no English here)
        let model = super::dictation::model_for(&d["info"], if d["info"]["models"]["tiny"].as_bool().unwrap_or(false) { "tiny" } else { "tinyasr" }, "en");
        let send = h.sender("Voice");
        self.wake = Some(Wake::spawn(util::script("dictate.py"), model, move |rest| send(Box::new(WakeHeard(rest)))));
    }

    fn wake_heard(&mut self, h: &mut Host, rest: String) {
        self.wake = None;
        if self.phase != Phase::Idle {
            return;
        }
        if rest.trim().is_empty() {
            let act = self.talk.wake(talk::mode(h.cfg()));
            return self.apply(h, act);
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
        self.stt.refresh(h);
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
            "mic" => self.mic(h),
            "start" => {
                self.sync();
                if self.phase != Phase::Listening && self.ready_for_new(h) {
                    let act = self.talk.mic();
                    self.apply(h, act);
                }
            }
            // Conversation mode (tts.rs): after a spoken answer, a moment's
            // listening for a follow-up; nothing said, it ends quietly
            "follow" => {
                self.sync();
                if self.phase == Phase::Idle {
                    let act = self.talk.follow();
                    self.apply(h, act);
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
            // the recognizer's setup (Settings → AI & Sidebar → Voice)
            "sttInstall" => {
                self.stt.job(h, "install", "");
                self.publish(h);
            }
            "sttDownload" => {
                self.stt.job(h, "download", &arg(0));
                self.publish(h);
            }
            "sttRemove" => {
                if self.phase == Phase::Idle {
                    self.spotting = false;
                    self.stt.job(h, "remove", &arg(0));
                    self.publish(h);
                }
            }
            "sttRefresh" => self.stt.refresh(h),
            "status" => {
                return Some(
                    json!({"phase": self.phase.name(), "heard": self.heard, "title": self.title, "wakeWord": self.wake.is_some() || self.spotting,
                    "talkMode": talk::mode(h.cfg()).word(), "engine": self.stt.usable(h.cfg()).unwrap_or("whisper"), "recognizer": self.stt.state(h.cfg())})
                    .to_string(),
                )
            }
            _ => {}
        }
        None
    }
    fn message(&mut self, h: &mut Host, msg: Box<dyn std::any::Any + Send>) {
        let msg = match msg.downcast::<Muted>() {
            Ok(m) => {
                if m.0 == self.session && matches!(self.phase, Phase::Listening | Phase::Hearing) {
                    self.cancel(h);
                    say_muted(h);
                }
                return;
            }
            Err(m) => m,
        };
        let msg = match msg.downcast::<SttMsg>() {
            Ok(m) => {
                match *m {
                    SttMsg::Line(gen, v) => {
                        if self.stt.current(gen) {
                            self.stt_line(h, v);
                        }
                    }
                    SttMsg::Gone(gen) => {
                        if self.stt.gone(gen) {
                            self.spotting = false;
                            if matches!(self.phase, Phase::Listening | Phase::Hearing) && self.engine == Engine::Stt {
                                self.say(h, "microphone-slash", "Voice commands didn't work", "Try again", SAID_MS);
                            }
                            match self.stt.rest_ms() {
                                0 => self.follow_wake(h),
                                ms => util::later(h.sender("Voice"), ms, Box::new(WakeAgain)),
                            }
                        }
                    }
                    other => {
                        if self.stt.setup_msg(h, &other) {
                            self.publish(h);
                            self.follow_wake(h);
                        }
                    }
                }
                return;
            }
            Err(m) => m,
        };
        let msg = match msg.downcast::<WakeAgain>() {
            Ok(_) => return self.follow_wake(h),
            Err(m) => m,
        };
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
                if s.0 == self.session && self.phase == Phase::Listening && self.engine == Engine::Whisper {
                    let act = self.talk.speech_end(s.1);
                    self.apply(h, act);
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
    fn quit(&mut self, _h: &mut Host) {
        self.stt.quit();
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
