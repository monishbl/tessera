//! Read aloud (28 Nov, Rust only): speech on this computer, a sentence at
//! a time. The words come from sherpa-onnx's offline TTS (Kokoro by
//! default; Piper, the fastest; Kitten, small) in a worker that keeps the
//! model loaded (shell/assets/scripts/tts.py `serve`; it ends by itself
//! after 5 minutes unused). Nothing leaves the computer: the runtime and
//! the voice are downloaded once (Settings → AI & Sidebar → Voice), then
//! it's offline.
//!
//! What's said: core's services::tts (no code, no URLs, no Markdown,
//! lists read as lists, a pause after each sentence by how it ends). An
//! answer streaming in is said as each sentence is whole, so speech starts
//! with the first one. Each sentence is made, then played (pw-play, else
//! paplay, else aplay) while the next is made; its loudness goes to the menu
//! bar 20 times a second (`ttsLevel`, 0..1: the edge light and the island's
//! wave), as the microphone's does while listening.
//!
//! When: the assistant's answer to a question asked by voice is spoken by
//! itself (`tts.speakAnswers`); typed, never. Every Read aloud button asks
//! (`tts.toggle`: Stop while it reads). Barge-in: Esc, ✕, a new question or
//! you starting to talk stop it at once (`tts.stop`). Conversation mode
//! (`tts.conversation`, off): after a spoken answer said to its end, voice
//! commands listen a moment for a follow-up (`voice.follow`).
//!
//! Calls (and the `tts` IPC target, the same names):
//!   tts.toggle [key, text, source?, lang?]  Read aloud / Stop (the key: what reads, "sidebar:3")
//!   tts.say [key, text, source?, lang?]     say it (whatever was being said stops)
//!   tts.speak [text, source?]     the same for the assistant's card (key "assistant")
//!   tts.stream [key, answer id, text, done, source, lang?]
//!                                 an answer as it streams (said if its source is a voice one)
//!   tts.stop [why]                stop now (esc | close | question | talk | button)
//!   tts.warm                      load the voice ahead (voice commands start listening)
//!   tts.preview [engine, voice]   a sample (Settings)
//!   tts.install | download [engine] | remove [engine] | refresh
//! State `tts`: {speaking, key, source, light, engine, ready, runtime,
//! models: {id: bool}, busy, progress, words, error}.

use serde_json::{json, Value};
use std::any::Any;
use std::collections::VecDeque;
use std::io::Write;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use tessera_core::host::{Host, Service};
use tessera_core::services::tts::{self as t, Chunk, Ready, Session, Why};

use crate::screen::util;

const NAME: &str = "Tts";
/// A text read aloud is at most this long (a long chat answer: its start)
const MOST: usize = 20_000;

enum Inner {
    Status(Value),
    /// a line from the worker (which one), and the worker gone
    Line(u64, Value),
    Gone(u64),
    Played { id: u64, seq: u64 },
    /// an install's or a download's line, and its end
    Job(Value),
    JobEnd,
}

struct Worker {
    gen: u64,
    child: Child,
    stdin: ChildStdin,
}

/// How a speech is said: the model, the voice's number, the language, the speed
#[derive(Clone, Default)]
struct How {
    model: String,
    sid: u32,
    lang: String,
    speed: f32,
}

#[derive(Default)]
pub struct Tts {
    session: Session,
    how: How,
    worker: Option<Worker>,
    worker_gen: u64,
    /// the player playing now
    player: Option<i32>,
    /// the level thread's ticket: a new one stops the old
    level_tok: Arc<AtomicU64>,
    /// answers already begun (key + id), so a stopped one isn't begun again
    begun: VecDeque<String>,
    // what's here
    runtime: bool,
    models: Value,
    status_asked: bool,
    busy: String,
    progress: f64,
    words: String,
    error: String,
    /// the key last told to the assistant (its card's Read aloud / Stop)
    told: String,
}

pub fn services() -> Vec<Box<dyn Service>> {
    vec![Box::new(Tts::default())]
}

/// The player for a WAV: PipeWire's, else PulseAudio's, else ALSA's
fn player() -> Option<&'static str> {
    ["pw-play", "paplay", "aplay"].into_iter().find(|p| tessera_core::util::on_path(p))
}

impl Tts {
    fn have(&self, id: &str) -> bool {
        self.models[id].as_bool().unwrap_or(false)
    }

    fn ready_engine(&self, h: &Host) -> Option<&'static t::Engine> {
        if !self.runtime {
            return None;
        }
        t::usable_engine(h.cfg(), |e| self.have(e))
    }

    fn publish(&mut self, h: &mut Host) {
        let key = self.session.key().to_string();
        let source = self.session.cur.as_ref().map(|s| s.source.clone()).unwrap_or_default();
        let ready = self.ready_engine(h).map(|e| e.id).unwrap_or("");
        h.set_state(
            "tts",
            json!({
                "speaking": self.session.speaking(),
                "key": key,
                "source": source,
                // (the assistant's answer being said: its light and wave follow the voice)
                "light": key == "assistant",
                "engine": t::chosen_engine(h.cfg()).id,
                "ready": ready,
                "runtime": self.runtime,
                "models": self.models,
                "busy": self.busy,
                "progress": self.progress,
                "words": self.words,
                "error": self.error,
                "player": player().is_some(),
            }),
        );
        if key != self.told {
            self.told = key.clone();
            h.ask("assistant.spoken", json!([key]));
        }
    }

    fn refresh(&mut self, h: &mut Host) {
        self.status_asked = true;
        let send = h.sender(NAME);
        std::thread::spawn(move || {
            let out = Command::new("python3").args(["-I", &util::script("tts.py"), "status"]).stdin(Stdio::null()).stderr(Stdio::null()).output();
            let v = out.ok().and_then(|o| serde_json::from_slice::<Value>(&o.stdout).ok()).unwrap_or(Value::Null);
            send(Box::new(Inner::Status(v)));
        });
    }

    // ── The worker ──────────────────────────────────────────────────────

    fn ensure_worker(&mut self, h: &mut Host) -> bool {
        match self.worker.as_mut().map(|w| matches!(w.child.try_wait(), Ok(None))) {
            Some(true) => return true,
            Some(false) => self.worker = None,
            None => {}
        }
        let child = Command::new("python3").args(["-I", &util::script("tts.py"), "serve"]).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn();
        let Ok(mut child) = child else {
            eprintln!("tessera-ui: tts: couldn't start the speech worker");
            return false;
        };
        self.worker_gen += 1;
        let gen = self.worker_gen;
        let (Some(stdin), Some(out)) = (child.stdin.take(), child.stdout.take()) else { return false };
        let send = h.sender(NAME);
        std::thread::spawn(move || {
            use std::io::BufRead;
            for l in std::io::BufReader::new(out).lines().map_while(Result::ok) {
                if let Ok(v) = serde_json::from_str::<Value>(&l) {
                    send(Box::new(Inner::Line(gen, v)));
                }
            }
            send(Box::new(Inner::Gone(gen)));
        });
        eprintln!("tessera-ui: tts: speech worker started");
        self.worker = Some(Worker { gen, child, stdin });
        true
    }

    fn to_worker(&mut self, h: &mut Host, v: Value) -> bool {
        for _ in 0..2 {
            if !self.ensure_worker(h) {
                return false;
            }
            if let Some(w) = &mut self.worker {
                if writeln!(w.stdin, "{v}").and_then(|_| w.stdin.flush()).is_ok() {
                    return true;
                }
            }
            // (it ended just now: once more, a new one)
            self.worker = None;
        }
        false
    }

    fn warm(&mut self, h: &mut Host) {
        if !t::speaks_answer(h.cfg(), "voice") {
            return;
        }
        if let Some(e) = self.ready_engine(h) {
            self.to_worker(h, json!({"warm": e.id}));
        }
    }

    // ── Saying ──────────────────────────────────────────────────────────

    /// Begin saying something (`open`: more of it comes). False when it can't be said here.
    fn begin(&mut self, h: &mut Host, key: &str, source: &str, lang: &str, sample: &str, engine_voice: Option<(&str, &str)>, quiet: bool) -> bool {
        let engine = match engine_voice {
            Some((e, _)) if self.runtime && self.have(e) => Some(t::engine(e)),
            Some(_) => None,
            None => self.ready_engine(h),
        };
        let Some(e) = engine else {
            if !quiet {
                self.not_set_up(h);
            }
            return false;
        };
        if player().is_none() {
            if !quiet {
                util::island_post(h, json!({"kind": "custom", "icon": "speaker-x", "title": "Can't play sound", "subtitle": "Install PipeWire's pw-play or PulseAudio's paplay", "color": "secondary"}), 5000);
            }
            return false;
        }
        let chosen = engine_voice.map(|x| x.1.to_string()).unwrap_or_else(|| h.cfg()["tts"]["voice"].as_str().unwrap_or("af_heart").to_string());
        let lang = t::lang_for(sample, lang);
        let v = t::voice_for(e, &chosen, &lang);
        // (the British voices with the British lexicon)
        let said_in = if !v.lang.is_empty() { v.lang } else if v.id.starts_with("bf_") || v.id.starts_with("bm_") { "en-gb" } else { "en" };
        self.how = How { model: e.id.into(), sid: v.sid, lang: said_in.into(), speed: t::speed(h.cfg()) };
        let (id, old) = self.session.begin(key, source, &lang, false);
        if let Some(old) = old {
            self.cancel(h, old);
        }
        eprintln!("tessera-ui: tts: say id={id} key={key} source={source} engine={} voice={} lang={}", e.id, v.id, self.how.lang);
        true
    }

    fn not_set_up(&mut self, h: &mut Host) {
        util::island_post(
            h,
            json!({"kind": "custom", "icon": "speaker-high", "title": "Read aloud isn't set up", "subtitle": "Download a voice in Settings", "color": "secondary",
                "action": "Open settings", "onAction": {"call": "panels.openSettings", "args": ["ai/voice", ""]}}),
            6000,
        );
    }

    /// Send sentences to be made
    fn send_chunks(&mut self, h: &mut Host, chunks: Vec<Chunk>) {
        let Some(id) = self.session.cur.as_ref().map(|s| s.id) else { return };
        let seqs = self.session.asked(chunks.len());
        for (c, seq) in chunks.into_iter().zip(seqs) {
            let msg = json!({"say": c.text, "id": id, "seq": seq, "model": self.how.model, "sid": self.how.sid, "speed": self.how.speed * c.pace, "pause": c.pause_ms, "lang": self.how.lang});
            if !self.to_worker(h, msg) {
                self.error = "The speech runtime didn't start. Set it up again in Settings.".into();
                return self.end(h, Why::Close);
            }
        }
    }

    fn say(&mut self, h: &mut Host, key: &str, text: &str, source: &str, lang: &str) {
        let text: String = text.chars().take(MOST).collect();
        if text.trim().is_empty() || !self.begin(h, key, source, lang, &text, None, false) {
            return self.publish(h);
        }
        self.session.close_text();
        let chunks = t::quick_start(t::chunks(&text, &mut t::Ctx::default()));
        if chunks.is_empty() {
            return self.end(h, Why::Done);
        }
        self.send_chunks(h, chunks);
        self.publish(h);
    }

    /// An answer as it streams: said when its question came by voice
    fn stream(&mut self, h: &mut Host, key: &str, aid: &str, text: &str, done: bool, source: &str, lang: &str) {
        let tag = format!("{key}#{aid}");
        let current = self.session.cur.as_ref().is_some_and(|s| s.key == key) && self.begun.back() == Some(&tag);
        if !current {
            // (begun once only: one stopped by barge-in isn't begun again)
            if self.begun.contains(&tag) || !t::speaks_answer(h.cfg(), source) || text.trim().is_empty() {
                return;
            }
            if !self.begin(h, key, source, lang, text, None, true) {
                return self.publish(h);
            }
            self.begun.push_back(tag);
            while self.begun.len() > 16 {
                self.begun.pop_front();
            }
            if let Some(s) = &mut self.session.cur {
                s.open = true;
            }
        }
        let Some(s) = &mut self.session.cur else { return };
        let text: String = text.chars().take(MOST).collect();
        let chunks = if done { s.streamer.finish(&text) } else { s.streamer.update(&text) };
        if done {
            s.open = false;
        }
        if !chunks.is_empty() {
            self.send_chunks(h, chunks);
        }
        if self.session.all_said() {
            return self.end(h, Why::Done);
        }
        self.publish(h);
    }

    fn toggle(&mut self, h: &mut Host, key: &str, text: &str, source: &str, lang: &str) {
        if self.session.speaking() && self.session.key() == key {
            return self.stop(h, Why::Button);
        }
        self.say(h, key, text, source, lang);
    }

    /// What was being made and played for `id` dropped
    fn cancel(&mut self, h: &mut Host, id: u64) {
        self.level_tok.fetch_add(1, Ordering::SeqCst);
        if let Some(p) = self.player.take() {
            unsafe { libc::kill(p, libc::SIGTERM) };
        }
        if self.worker.is_some() {
            self.to_worker(h, json!({"cancel": id}));
        }
        let _ = h.st.tx.send(tessera_core::Msg::Part("menubar", Box::new(json!({"ttsLevel": 0.0}))));
    }

    fn stop(&mut self, h: &mut Host, why: Why) {
        if !self.session.speaking() {
            return;
        }
        eprintln!("tessera-ui: tts: stopped ({})", why.word());
        self.end(h, why);
    }

    /// It's over: said to its end, or stopped
    fn end(&mut self, h: &mut Host, why: Why) {
        let cur = self.session.cur.take();
        if let Some(s) = &cur {
            for r in &s.ready {
                let _ = std::fs::remove_file(&r.wav);
            }
            self.cancel(h, s.id);
        }
        self.publish(h);
        // (Conversation mode: a follow-up listened for)
        if let Some(s) = cur {
            if t::listens_after(h.cfg(), &s.source, why == Why::Done) {
                h.ask("voice.follow", json!([]));
            }
        }
    }

    fn play(&mut self, h: &mut Host, id: u64, r: Ready) {
        let Some(p) = player() else { return self.end(h, Why::Close) };
        let mut c = Command::new(p);
        if p == "aplay" {
            c.arg("-q");
        }
        let child = c.arg(&r.wav).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn();
        let Ok(mut child) = child else {
            let _ = std::fs::remove_file(&r.wav);
            return self.end(h, Why::Close);
        };
        self.player = Some(child.id() as i32);
        let (send, seq, wav) = (h.sender(NAME), r.seq, r.wav.clone());
        std::thread::spawn(move || {
            let _ = child.wait();
            let _ = std::fs::remove_file(&wav);
            send(Box::new(Inner::Played { id, seq }));
        });
        // (its loudness, 20 a second, as it plays)
        let tok = self.level_tok.fetch_add(1, Ordering::SeqCst) + 1;
        let (now, tx, levels) = (self.level_tok.clone(), h.st.tx.clone(), r.levels);
        std::thread::spawn(move || {
            let t0 = std::time::Instant::now();
            for (k, l) in levels.iter().enumerate() {
                if now.load(Ordering::SeqCst) != tok {
                    return;
                }
                let _ = tx.send(tessera_core::Msg::Part("menubar", Box::new(json!({"ttsLevel": l}))));
                let due = std::time::Duration::from_millis(50 * (k as u64 + 1));
                if let Some(w) = due.checked_sub(t0.elapsed()) {
                    std::thread::sleep(w);
                }
            }
            if now.load(Ordering::SeqCst) == tok {
                let _ = tx.send(tessera_core::Msg::Part("menubar", Box::new(json!({"ttsLevel": 0.0}))));
            }
        });
    }

    fn line(&mut self, h: &mut Host, v: Value) {
        let id = v["id"].as_u64().unwrap_or(0);
        let seq = v["seq"].as_u64().unwrap_or(0);
        let wav = v["wav"].as_str().unwrap_or("").to_string();
        if !self.session.is(id) {
            if !wav.is_empty() {
                let _ = std::fs::remove_file(&wav);
            }
            return;
        }
        let r = if wav.is_empty() {
            eprintln!("tessera-ui: tts: a sentence couldn't be made: {}", v["error"].as_str().unwrap_or("?"));
            None
        } else {
            if seq == 0 {
                eprintln!("tessera-ui: tts: first sentence made in {} ms ({} ms of speech)", v["synth_ms"].as_u64().unwrap_or(0), v["ms"].as_u64().unwrap_or(0));
            }
            Some(Ready { seq, wav, ms: v["ms"].as_u64().unwrap_or(0), levels: v["levels"].as_array().map(|l| l.iter().filter_map(|x| x.as_f64()).map(|x| x as f32).collect()).unwrap_or_default() })
        };
        if let Some(next) = self.session.made(id, seq, r) {
            self.play(h, id, next);
        } else if self.session.all_said() {
            self.end(h, Why::Done);
        }
    }

    fn played(&mut self, h: &mut Host, id: u64, seq: u64) {
        if !self.session.is(id) {
            return;
        }
        self.player = None;
        if let Some(next) = self.session.played(id, seq) {
            self.play(h, id, next);
        } else if self.session.all_said() {
            self.end(h, Why::Done);
        }
    }

    // ── Setting it up ───────────────────────────────────────────────────

    fn job(&mut self, h: &mut Host, what: &str, arg: &str) {
        if !self.busy.is_empty() {
            return;
        }
        if what != "install" && !t::ENGINES.iter().any(|e| e.id == arg) {
            return;
        }
        self.busy = if what == "install" { "install".into() } else { arg.into() };
        self.progress = 0.0;
        self.words = if what == "install" { "Setting up…".into() } else { "Starting…".into() };
        self.error.clear();
        // (a removed voice: the worker lets go of it)
        if what == "remove" {
            if let Some(mut w) = self.worker.take() {
                let _ = w.child.kill();
                let _ = w.child.wait();
            }
        }
        let mut args = vec!["-I".to_string(), util::script("tts.py"), what.to_string()];
        if what != "install" {
            args.push(arg.into());
        }
        let child = Command::new("python3").args(&args).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn();
        let Ok(mut child) = child else {
            self.busy.clear();
            self.error = "Python 3 isn't here".into();
            return self.publish(h);
        };
        let send = h.sender(NAME);
        std::thread::spawn(move || {
            use std::io::BufRead;
            if let Some(out) = child.stdout.take() {
                for l in std::io::BufReader::new(out).lines().map_while(Result::ok) {
                    if let Ok(v) = serde_json::from_str::<Value>(&l) {
                        send(Box::new(Inner::Job(v)));
                    }
                }
            }
            let _ = child.wait();
            send(Box::new(Inner::JobEnd));
        });
        self.publish(h);
    }

    fn act(&mut self, h: &mut Host, f: &str, a: &[String]) {
        let arg = |i: usize| a.get(i).cloned().unwrap_or_default();
        if !self.status_asked {
            self.refresh(h);
        }
        match f {
            "toggle" => self.toggle(h, &arg(0), &arg(1), &arg(2), &arg(3)),
            "say" => self.say(h, &arg(0), &arg(1), &arg(2), &arg(3)),
            // (assist-ui's name: the assistant card's answer)
            "speak" => self.say(h, "assistant", &arg(0), &arg(1), ""),
            "stream" => {
                let done = matches!(arg(3).as_str(), "true" | "1" | "yes");
                self.stream(h, &arg(0), &arg(1), &arg(2), done, &arg(4), &arg(5))
            }
            "stop" => self.stop(h, Why::from_word(&arg(0))),
            "warm" => self.warm(h),
            "preview" => {
                let (e, v) = (arg(0), arg(1));
                let e = if e.is_empty() { t::chosen_engine(h.cfg()).id.to_string() } else { e };
                let lang = t::engine(&e).other_langs.iter().chain(t::engine(&e).voices).find(|x| x.id == v).map_or("", |x| x.lang);
                let sample = "Hi! This is how I'll sound when I read to you. Is this pace all right?";
                if self.begin(h, "preview", "", lang, sample, Some((&e, &v)), false) {
                    self.session.close_text();
                    let chunks = t::chunks(sample, &mut t::Ctx::default());
                    self.send_chunks(h, chunks);
                }
                self.publish(h);
            }
            "install" => self.job(h, "install", ""),
            "download" => {
                // (no runtime yet: it's set up first, then the voice)
                if !self.runtime {
                    self.job(h, "install", "");
                    self.busy = format!("install+{}", arg(0));
                    return self.publish(h);
                }
                self.job(h, "download", &arg(0))
            }
            "remove" => self.job(h, "remove", &arg(0)),
            "refresh" => self.refresh(h),
            other => eprintln!("tessera-ui: host: no tts call {other}"),
        }
    }
}

impl Service for Tts {
    fn name(&self) -> &'static str {
        NAME
    }
    fn calls(&self) -> &'static [&'static str] {
        &["tts"]
    }
    fn ipc_targets(&self) -> &'static [&'static str] {
        &["tts"]
    }
    fn start(&mut self, h: &mut Host) {
        self.models = json!({});
        self.refresh(h);
        self.publish(h);
    }
    fn call(&mut self, h: &mut Host, call: &str, args: &Value) {
        let f = call.strip_prefix("tts.").unwrap_or("");
        let a: Vec<String> = args.as_array().map(|l| l.iter().map(|v| v.as_str().map(String::from).unwrap_or_else(|| v.to_string())).collect()).unwrap_or_default();
        self.act(h, f, &a);
    }
    fn ipc(&mut self, h: &mut Host, _target: &str, func: &str, args: &[String]) -> Option<String> {
        if func == "status" {
            return Some(json!({"speaking": self.session.speaking(), "key": self.session.key(), "runtime": self.runtime, "models": self.models, "engine": self.ready_engine(h).map(|e| e.id)}).to_string());
        }
        self.act(h, func, args);
        None
    }
    fn message(&mut self, h: &mut Host, msg: Box<dyn Any + Send>) {
        let Ok(inner) = msg.downcast::<Inner>() else { return };
        match *inner {
            Inner::Status(v) => {
                self.runtime = v["runtime"].as_bool().unwrap_or(false);
                self.models = if v["models"].is_object() { v["models"].clone() } else { json!({}) };
                self.publish(h);
            }
            Inner::Line(gen, v) => {
                if self.worker.as_ref().is_some_and(|w| w.gen == gen) {
                    self.line(h, v);
                }
            }
            Inner::Gone(gen) => {
                if self.worker.as_ref().is_some_and(|w| w.gen == gen) {
                    if let Some(mut w) = self.worker.take() {
                        let _ = w.child.wait();
                    }
                    eprintln!("tessera-ui: tts: speech worker ended");
                    // (it ended while something was being made: that's over)
                    if self.session.cur.as_ref().is_some_and(|s| s.asked > 0) {
                        self.error = "The voice stopped working. Try downloading it again in Settings.".into();
                        self.end(h, Why::Close);
                    }
                }
            }
            Inner::Played { id, seq } => self.played(h, id, seq),
            Inner::Job(v) => {
                if let (Some(d), Some(n)) = (v["done"].as_f64(), v["total"].as_f64()) {
                    self.progress = if n > 0.0 { d / n } else { 0.0 };
                    self.words = format!("{:.0} of {:.0} MB", d / 1e6, n / 1e6);
                } else if let Some(w) = v["words"].as_str() {
                    self.words = w.into();
                }
                if v["ok"].as_bool() == Some(false) {
                    self.error = v["error"].as_str().unwrap_or("It didn't work").to_string();
                }
                self.publish(h);
            }
            Inner::JobEnd => {
                let after = self.busy.strip_prefix("install+").map(String::from);
                self.busy.clear();
                self.refresh(h);
                // (the runtime set up for a download: now the voice)
                if let Some(e) = after.filter(|_| self.error.is_empty()) {
                    self.runtime = true;
                    self.job(h, "download", &e);
                }
                self.publish(h);
            }
        }
    }
    fn quit(&mut self, _h: &mut Host) {
        if let Some(p) = self.player.take() {
            unsafe { libc::kill(p, libc::SIGTERM) };
        }
        if let Some(mut w) = self.worker.take() {
            let _ = w.child.kill();
            let _ = w.child.wait();
        }
    }
}
