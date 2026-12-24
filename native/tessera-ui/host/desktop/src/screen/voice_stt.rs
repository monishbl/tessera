//! Voice commands' recognizer (voice2, 28 Nov): the worker that listens
//! (shell/assets/scripts/stt.py `serve`: sherpa-onnx with Parakeet or
//! Moonshine, Silero's voice detection, the "Hey Tessera" spotter; in
//! Read aloud's runtime) and its setup (Settings → AI & Sidebar → Voice:
//! `stt.py install | download | remove | status`). The voice service
//! (voice.rs) owns it and gets its lines as `SttMsg::Line`.
//!
//! The worker keeps the model loaded and ends by itself after 5 minutes
//! unused (not while it listens or spots the wake word; spotting, it lets
//! the model go after 30). It opens the
//! microphone only while it listens or spots.

use super::util;
use serde_json::{json, Value};
use std::io::Write;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::time::{Duration, Instant};
use tessera_core::host::Host;
use tessera_core::services::talk;

/// What the worker and the setup jobs tell the voice service
pub enum SttMsg {
    Status(Value),
    /// a line of the worker (its number), and the worker gone
    Line(u64, Value),
    Gone(u64),
    Job(Value),
    JobEnd,
}

/// A worker that ended this soon didn't end by itself: something is wrong
const SOON: Duration = Duration::from_secs(60);

/// How long the wake word waits before it starts the worker again, after
/// this many ended soon in a row: 2 s doubling to 5 minutes (one that dies as
/// it starts was started again at once, without end, 24 Dec)
fn rest_after(soon: u32) -> u64 {
    if soon == 0 { 0 } else { (2_000u64 << (soon - 1).min(8)).min(300_000) }
}

struct Worker {
    gen: u64,
    started: Instant,
    child: Child,
    stdin: ChildStdin,
}

#[derive(Default)]
pub struct Stt {
    worker: Option<Worker>,
    gen: u64,
    /// workers in a row that ended soon after they started
    soon: u32,
    /// the wake word doesn't start it before this
    rest_until: Option<Instant>,
    pub runtime: bool,
    models: Value,
    spotter: bool,
    busy: String,
    progress: f64,
    words: String,
    error: String,
}

impl Stt {
    /// The recognizer to listen with: the one chosen when it's here, else any
    /// that is (None: Dictation's whisper.cpp, as before)
    pub fn usable(&self, cfg: &Value) -> Option<&'static str> {
        let chosen = talk::chosen_recognizer(cfg).id;
        if !self.runtime {
            return None;
        }
        std::iter::once(chosen).chain(talk::RECOGNIZERS.iter().map(|r| r.id)).find(|id| self.models[*id].as_bool().unwrap_or(false))
    }

    /// The wake word's spotter is here (it comes with every recognizer)
    pub fn spots(&self, cfg: &Value) -> bool {
        self.spotter && self.usable(cfg).is_some()
    }

    /// For Settings: what's here and what's being done
    pub fn state(&self, cfg: &Value) -> Value {
        json!({"runtime": self.runtime, "models": self.models, "spotter": self.spotter, "ready": self.usable(cfg).unwrap_or(""),
            "busy": self.busy, "progress": self.progress, "words": self.words, "error": self.error})
    }

    pub fn refresh(&mut self, h: &mut Host) {
        let send = h.sender("Voice");
        std::thread::spawn(move || {
            let out = Command::new("python3").args(["-I", &util::script("stt.py"), "status"]).stdin(Stdio::null()).stderr(Stdio::null()).output();
            let v = out.ok().and_then(|o| serde_json::from_slice::<Value>(&o.stdout).ok()).unwrap_or(Value::Null);
            send(Box::new(SttMsg::Status(v)));
        });
    }

    pub fn running(&mut self) -> bool {
        match self.worker.as_mut().map(|w| matches!(w.child.try_wait(), Ok(None))) {
            Some(true) => true,
            Some(false) => {
                self.worker = None;
                false
            }
            None => false,
        }
    }

    fn ensure(&mut self, h: &mut Host) -> bool {
        if self.running() {
            return true;
        }
        let child = Command::new("python3").args(["-I", &util::script("stt.py"), "serve"]).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn();
        let Ok(mut child) = child else {
            eprintln!("tessera-ui: voice: couldn't start the recognizer");
            return false;
        };
        self.gen += 1;
        let gen = self.gen;
        let (Some(stdin), Some(out)) = (child.stdin.take(), child.stdout.take()) else { return false };
        let send = h.sender("Voice");
        std::thread::spawn(move || {
            use std::io::BufRead;
            for l in std::io::BufReader::new(out).lines().map_while(Result::ok) {
                if let Ok(v) = serde_json::from_str::<Value>(&l) {
                    send(Box::new(SttMsg::Line(gen, v)));
                }
            }
            send(Box::new(SttMsg::Gone(gen)));
        });
        eprintln!("tessera-ui: voice: recognizer started");
        self.worker = Some(Worker { gen, started: Instant::now(), child, stdin });
        true
    }

    /// A line to the worker (started when it isn't)
    pub fn send(&mut self, h: &mut Host, v: Value) -> bool {
        for _ in 0..2 {
            if !self.ensure(h) {
                return false;
            }
            if let Some(w) = &mut self.worker {
                if writeln!(w.stdin, "{v}").and_then(|_| w.stdin.flush()).is_ok() {
                    return true;
                }
            }
            self.worker = None;
        }
        false
    }

    /// A line only if it's running (nothing to stop otherwise)
    pub fn tell(&mut self, v: Value) {
        if let Some(w) = &mut self.worker {
            let _ = writeln!(w.stdin, "{v}").and_then(|_| w.stdin.flush());
        }
    }

    /// Is this line from the worker running now?
    pub fn current(&self, gen: u64) -> bool {
        self.worker.as_ref().is_some_and(|w| w.gen == gen)
    }

    /// The worker ended (its line said so)
    pub fn gone(&mut self, gen: u64) -> bool {
        if !self.current(gen) {
            return false;
        }
        if let Some(mut w) = self.worker.take() {
            let _ = w.child.wait();
            self.soon = if w.started.elapsed() < SOON { self.soon + 1 } else { 0 };
            self.rest_until = Some(Instant::now() + Duration::from_millis(self.rest_ms()));
        }
        eprintln!("tessera-ui: voice: recognizer ended");
        true
    }

    /// ms before the wake word may start it again (0: at once)
    pub fn rest_ms(&self) -> u64 {
        rest_after(self.soon)
    }
    /// Set up again, or the wake word chosen anew: no rest left from before
    pub fn rested(&mut self) {
        self.soon = 0;
        self.rest_until = None;
    }
    pub fn resting(&self) -> bool {
        // (one started since, by the talk key, runs: nothing to wait for)
        self.worker.is_none() && self.rest_until.is_some_and(|t| Instant::now() < t)
    }

    pub fn quit(&mut self) {
        if let Some(mut w) = self.worker.take() {
            let _ = w.child.kill();
            let _ = w.child.wait();
        }
    }

    // ── Setting it up ───────────────────────────────────────────────────

    /// install | download MODEL | remove MODEL (one at a time)
    pub fn job(&mut self, h: &mut Host, what: &str, arg: &str) {
        if !self.busy.is_empty() || !matches!(what, "install" | "download" | "remove") {
            return;
        }
        if what != "install" && !talk::RECOGNIZERS.iter().any(|r| r.id == arg) {
            return;
        }
        // (no runtime yet: it's set up first, then the model)
        if what == "download" && !self.runtime {
            self.job(h, "install", "");
            self.busy = format!("install+{arg}");
            return;
        }
        self.busy = if what == "install" { "install".into() } else { arg.into() };
        self.progress = 0.0;
        self.words = if what == "install" { "Setting up…".into() } else { "Starting…".into() };
        self.error.clear();
        if what == "remove" {
            self.quit(); // (the worker lets go of it)
        }
        let mut args = vec!["-I".to_string(), util::script("stt.py"), what.to_string()];
        if what != "install" {
            args.push(arg.into());
        }
        let Ok(mut child) = Command::new("python3").args(&args).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn() else {
            self.busy.clear();
            self.error = "Python 3 isn't here".into();
            return;
        };
        let send = h.sender("Voice");
        std::thread::spawn(move || {
            use std::io::BufRead;
            if let Some(out) = child.stdout.take() {
                for l in std::io::BufReader::new(out).lines().map_while(Result::ok) {
                    if let Ok(v) = serde_json::from_str::<Value>(&l) {
                        send(Box::new(SttMsg::Job(v)));
                    }
                }
            }
            let _ = child.wait();
            send(Box::new(SttMsg::JobEnd));
        });
    }

    /// The setup's messages (true: the state changed)
    pub fn setup_msg(&mut self, h: &mut Host, m: &SttMsg) -> bool {
        match m {
            SttMsg::Status(v) => {
                self.runtime = v["runtime"].as_bool().unwrap_or(false);
                self.models = if v["models"].is_object() { v["models"].clone() } else { json!({}) };
                self.spotter = v["spotter"].as_bool().unwrap_or(false);
                true
            }
            SttMsg::Job(v) => {
                if let (Some(d), Some(n)) = (v["done"].as_f64(), v["total"].as_f64()) {
                    self.progress = if n > 0.0 { d / n } else { 0.0 };
                    self.words = format!("{:.0} of {:.0} MB", d / 1e6, n / 1e6);
                } else if let Some(w) = v["words"].as_str() {
                    self.words = w.into();
                }
                if v["ok"].as_bool() == Some(false) {
                    self.error = v["error"].as_str().unwrap_or("It didn't work").to_string();
                }
                true
            }
            SttMsg::JobEnd => {
                let after = self.busy.strip_prefix("install+").map(String::from);
                self.busy.clear();
                self.rested();
                self.refresh(h);
                if let Some(m) = after.filter(|_| self.error.is_empty()) {
                    self.runtime = true;
                    self.job(h, "download", &m);
                }
                true
            }
            _ => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_worker_that_keeps_ending_is_started_ever_less_often() {
        assert_eq!(rest_after(0), 0);
        assert_eq!(rest_after(1), 2_000);
        assert_eq!(rest_after(3), 8_000);
        assert_eq!(rest_after(8), 256_000);
        assert_eq!(rest_after(9), 300_000);
        assert_eq!(rest_after(u32::MAX), 300_000);
    }
}
