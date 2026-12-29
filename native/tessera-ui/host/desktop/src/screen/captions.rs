//! Live captions (shell/services/Captions.qml + modules/captions/
//! CaptionsFeed.qml and the data half of CaptionsWindow.qml): subtitles for
//! the sound this computer plays, made here by assets/scripts/captions.py
//! (TinyASR, listen.rs; else whisper.cpp's Tiny model; never the microphone,
//! nothing saved).
//!
//! The helper runs while `captions.enabled` and it is set up (TinyASR's pack
//! for the language, or whisper.cpp and its Tiny: `dictate.py status`). What the Rust captions
//! surface shows is said to it as `{"to":"captions","state":{…}}`; it asks
//! (`ask("captions", ["off"])`, `["place", x, y]`) to turn them off or keep
//! the bar's place. `qs ipc call captions toggle | on | off | demo`.
//! For Settings it publishes the host state "captions" (ready,
//! error, languages, canDownload, mb) and answers `captions [download|refresh]`.
//!
//! Translate captions (captions.translate, Live Translate): each finished
//! line is translated into translate.target (the system's language when
//! unset) as it comes, a few at a time (core's translate::Batcher: after
//! 0.6 s without a new line, 2 s at most, 4 lines at most), by a model on
//! this computer when there is one (Ollama). Otherwise by the chosen AI model or
//! translate-shell, but only after asking once ("Translate captions with
//! …?", a notification with Send / Not now) for this session (until the
//! shell restarts; translate.noAskCaptions: never asked). Until a line's
//! translation is back, it shows as said.

use super::dictation::{model_ready, pack_for, tiny_ready};
use super::util;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::process::{Command, Stdio};
use tessera_core::host::{Host, Service};
use tessera_core::services::ai::translate::{self as lt, Batcher, Route};
use tessera_core::services::clients::Windows;

struct Status(Value);

/// Dictation.languages (the ones offered for Dictation and Live captions)
const LANGUAGES: &[(&str, &str)] = &[
    ("", "Same as the system"), ("auto", "Automatic"), ("en", "English"), ("hi", "Hindi"), ("es", "Spanish"), ("fr", "French"), ("de", "German"),
    ("it", "Italian"), ("pt", "Portuguese"), ("nl", "Dutch"), ("ru", "Russian"), ("ar", "Arabic"), ("zh", "Chinese"), ("ja", "Japanese"), ("ko", "Korean"),
    ("ta", "Tamil"), ("te", "Telugu"), ("bn", "Bengali"), ("ur", "Urdu"), ("tr", "Turkish"), ("pl", "Polish"), ("uk", "Ukrainian"),
];
struct Line(String);
struct Ended(u64);
struct Retry;
/// Translate captions: a batch is due (maybe)
struct Flush;
/// Translate captions: what came back
enum Tr {
    /// the translations of these lines
    Done(Vec<u64>, Vec<String>),
    /// none (offline, a model's error, the cloud said no to): they stay as said
    Failed(String),
    /// the route leaves the computer: asked first (the batch, and where it'd go)
    AskFirst(Vec<(u64, String)>, Route),
    /// the answer: Send (true) or Not now
    Answer(bool),
}

/// Asked whether captions may go to the cloud to be translated (this session)
#[derive(Clone, Copy, Debug, Default, PartialEq)]
enum Asked {
    #[default]
    Not,
    Asking,
    Yes,
    No,
}

#[derive(Default)]
pub struct CaptionsSvc {
    info: Value,
    kept: util::Kept,
    lines: Vec<String>,
    partial: String,
    quiet: bool,
    error: String,
    was_enabled: bool,
    last: Option<Value>,
    language: String,
    /// quick failures in a row (the helper ended within a minute of its
    /// start), and when it last started: the retry backs off, then stops
    fails: u32,
    started_at: i64,
    /// Translate captions: each line's id (beside `lines`), the next one,
    /// the translations come back, the lines waiting, and the session's answer
    ids: Vec<u64>,
    next_id: u64,
    translated: HashMap<u64, String>,
    batch: Batcher,
    asked: Asked,
    was_translating: bool,
}

/// The pause before the helper is started again after `fails` quick failures
/// (None: given up until captions are turned off and on, or the language changes)
fn retry_after(fails: u32) -> Option<u64> {
    match fails {
        0 | 1 => Some(3000),
        2 => Some(10_000),
        3 => Some(60_000),
        _ => None,
    }
}

impl CaptionsSvc {
    pub fn new() -> Self {
        Self { quiet: true, ..Default::default() }
    }

    fn enabled(h: &Host) -> bool {
        h.cfg()["captions"]["enabled"].as_bool().unwrap_or(false)
    }
    fn placement(h: &Host) -> String {
        h.cfg()["captions"]["placement"].as_str().filter(|s| !s.is_empty()).unwrap_or("bar").into()
    }
    /// The language set ("auto" unless one is)
    fn language_set(h: &Host) -> String {
        h.cfg()["captions"]["language"].as_str().filter(|s| !s.is_empty()).unwrap_or("auto").to_string()
    }
    fn ready(&self, h: &Host) -> bool {
        tiny_ready(&self.info, &Self::language_set(h)) || model_ready(&self.info, "tiny", "")
    }
    /// Line i as shown: its translation once it's back
    fn line(&self, i: usize) -> String {
        let said = self.lines.get(i).cloned().unwrap_or_default();
        self.ids.get(i).and_then(|id| self.translated.get(id)).cloned().unwrap_or(said)
    }
    fn latest(&self) -> String {
        if !self.partial.is_empty() {
            self.partial.clone()
        } else if self.lines.is_empty() {
            String::new()
        } else {
            self.line(self.lines.len() - 1)
        }
    }
    fn previous(&self) -> String {
        if !self.partial.is_empty() {
            if self.lines.is_empty() { String::new() } else { self.line(self.lines.len() - 1) }
        } else if self.lines.len() >= 2 {
            self.line(self.lines.len() - 2)
        } else {
            String::new()
        }
    }

    /// Translate captions: send the waiting lines when they're due (else
    /// look again when they will be)
    fn tr_flush(&mut self, h: &mut Host) {
        let now = tessera_core::util::now_ms();
        match self.batch.wait(now) {
            None => return,
            Some(ms) if ms > 0 => return util::later(h.sender("Captions"), ms as u64, Box::new(Flush)),
            _ => {}
        }
        if self.asked == Asked::Asking {
            return;
        }
        let items = self.batch.take();
        if items.is_empty() {
            return;
        }
        let cfg = h.cfg().clone();
        let (yes, no) = (self.asked == Asked::Yes, self.asked == Asked::No);
        let send = h.sender("Captions");
        std::thread::spawn(move || {
            let class = lt::active_class();
            let route = lt::resolve(&cfg, &class);
            if route.leaves() && no {
                return send(Box::new(Tr::Failed(String::new())));
            }
            if lt::needs_ask(&cfg, tessera_core::services::ai::cloud_ask::Feature::Captions, &route, yes) {
                return send(Box::new(Tr::AskFirst(items, route)));
            }
            let (ids, texts): (Vec<u64>, Vec<String>) = items.into_iter().unzip();
            match lt::run(&route, &texts, &lt::target(&cfg), &cfg) {
                Ok(out) => send(Box::new(Tr::Done(ids, out))),
                Err(e) => send(Box::new(Tr::Failed(e))),
            }
        });
    }

    /// Translate captions: asked once this session, as a notification
    fn tr_ask(&mut self, h: &mut Host, route: &Route) {
        self.asked = Asked::Asking;
        let name = route.name();
        let lang = lt::language_name(&lt::target(h.cfg()));
        let send = h.sender("Captions");
        std::thread::spawn(move || {
            let title = format!("Translate captions with {name}?");
            let body = format!("Each caption is sent to {name} to translate it into {lang}. Asked once until you log out. To translate on this computer instead, install Ollama and a model.");
            let out = Command::new("timeout")
                .args(["600", "notify-send", "-a", "Live captions", "-i", "preferences-desktop-locale", "-A", "send=Send", "-A", "no=Not now", "--", &title, &body])
                .stdin(Stdio::null())
                .stderr(Stdio::null())
                .output();
            let yes = out.is_ok_and(|o| String::from_utf8_lossy(&o.stdout).trim() == "send");
            send(Box::new(Tr::Answer(yes)));
        });
    }

    fn tr_message(&mut self, h: &mut Host, m: Tr) {
        let now = tessera_core::util::now_ms();
        match m {
            Tr::Done(ids, out) => {
                self.batch.finished(now);
                for (id, t) in ids.into_iter().zip(out) {
                    // (only lines still kept)
                    if self.ids.contains(&id) && !t.trim().is_empty() {
                        self.translated.insert(id, t.trim().to_string());
                    }
                }
                self.translated.retain(|id, _| self.ids.contains(id));
                self.send(h);
            }
            Tr::Failed(e) => {
                self.batch.finished(now);
                if !e.is_empty() {
                    eprintln!("tessera-ui: live captions: couldn't translate: {e}");
                }
            }
            Tr::AskFirst(items, route) => {
                self.batch.put_back(items, now);
                if self.asked == Asked::Not {
                    self.tr_ask(h, &route);
                }
                return;
            }
            Tr::Answer(yes) => {
                self.asked = if yes { Asked::Yes } else { Asked::No };
                if !yes {
                    self.batch.clear();
                    return;
                }
            }
        }
        self.tr_flush(h);
    }

    fn refresh(&self, h: &Host) {
        let send = h.sender("Captions");
        std::thread::spawn(move || {
            let out = Command::new("python3").args(["-I", &util::script("dictate.py"), "status"]).stdin(Stdio::null()).stderr(Stdio::null()).output();
            if let Ok(o) = out {
                if let Ok(v) = serde_json::from_slice::<Value>(&o.stdout) {
                    send(Box::new(Status(v)));
                }
            }
        });
    }

    /// Run the helper while wanted (enabled and ready), stop it otherwise
    fn follow(&mut self, h: &mut Host) {
        let enabled = Self::enabled(h);
        let lang = Self::language_set(h);
        if enabled != self.was_enabled {
            self.was_enabled = enabled;
            if enabled && !self.ready(h) {
                self.refresh(h); // (installed since it was last looked at?)
            }
            self.lines.clear();
            self.ids.clear();
            self.translated.clear();
            self.batch.clear();
            self.partial.clear();
            self.error.clear();
            self.fails = 0;
        }
        let translating = lt::captions_need(h.cfg());
        if translating != self.was_translating {
            self.was_translating = translating;
            self.translated.clear();
            self.batch.clear();
            // (turned on again: Not now can become Send)
            if translating && self.asked == Asked::No {
                self.asked = Asked::Not;
            }
        }
        let want = enabled && self.ready(h);
        // (the language changed: started again with it)
        if self.kept.running() && (!want || lang != self.language) {
            self.kept.stop();
        }
        if lang != self.language {
            self.fails = 0;
        }
        if want && !self.kept.running() && retry_after(self.fails).is_none() {
            return self.send(h);
        }
        if want && !self.kept.running() {
            self.language = lang.clone();
            let cmd: Vec<String> = [util::script("watch.sh"), "python3".into(), "-I".into(), util::script("captions.py"), "run".into(), lang].into();
            let (s1, s2) = (h.sender("Captions"), h.sender("Captions"));
            let gen = self.kept.next_gen();
            if self.kept.start(&cmd, move |l| s1(Box::new(Line(l))), move || s2(Box::new(Ended(gen)))) {
                self.started_at = tessera_core::util::now_ms();
                // (the reason it failed stays up until a line arrives)
                if self.fails == 0 {
                    self.error.clear();
                }
            }
        }
        self.send(h);
    }

    fn video_rect(&self, h: &Host, screen: &str) -> Value {
        let full = json!({"x": 0, "y": 0, "w": 1280, "h": 800});
        let Some(w) = h.st.shell.get::<Windows>() else { return full };
        let Some(mon) = w.monitor(screen) else { return full };
        let (lw, lh) = mon.logical();
        let full = json!({"x": 0, "y": 0, "w": lw, "h": lh});
        // (the window in front on that display, else the whole display)
        match w.active_client() {
            Some(c) if c.monitor == mon.id && !c.hidden && c.size.0 > 0 => json!({"x": c.at.0 - mon.x, "y": c.at.1 - mon.y, "w": c.size.0, "h": c.size.1}),
            _ => full,
        }
    }

    /// What Settings -> Accessibility reads of it (Captions.ready,
    /// error; Dictation.languages): the host state "captions"
    fn publish(&self, h: &mut Host) {
        let langs: Vec<Value> = LANGUAGES.iter().map(|(v, l)| json!({"value": v, "label": l})).collect();
        h.set_state("captions", json!({"ready": self.ready(h), "error": self.error, "languages": langs,
            "canDownload": pack_for(&self.info, &Self::language_set(h)).is_some(),
            "mb": pack_for(&self.info, &Self::language_set(h)).map(|p| self.info["sizes"][p].clone()).unwrap_or_default()}));
    }

    /// What the surface shows (CaptionsFeed.qml's `feed`), when it changed
    fn send(&mut self, h: &mut Host) {
        self.publish(h);
        let ready = self.ready(h);
        let shown = Self::enabled(h) && Self::placement(h) != "island";
        let screen = h.st.shell.get::<Windows>().and_then(|w| w.focused_monitor().map(|m| m.name.clone())).unwrap_or_default();
        let latest = if !ready {
            "Live captions need setting up: Settings → Accessibility".to_string()
        } else if !self.error.is_empty() {
            self.error.clone()
        } else if !self.latest().is_empty() {
            self.latest()
        } else {
            "Captions appear here when something speaks".into()
        };
        let previous = if ready && self.error.is_empty() { self.previous() } else { String::new() };
        let hint = !ready || !self.error.is_empty() || self.latest().is_empty();
        let dim = ready && self.error.is_empty() && self.quiet && self.partial.is_empty();
        let lines_hint = if !self.error.is_empty() {
            self.error.clone()
        } else if !self.latest().is_empty() {
            String::new()
        } else if !ready {
            "Live captions need setting up: Settings → Accessibility".into()
        } else {
            "Captions appear here when something speaks".into()
        };
        let c = &h.cfg()["captions"];
        let state = json!({
            "on": shown, "placement": Self::placement(h), "screen": screen, "latest": latest, "previous": previous, "hint": hint, "dim": dim,
            "bar": {"x": c["barX"].as_f64().unwrap_or(-1.0), "y": c["barY"].as_f64().unwrap_or(-1.0)},
            "video": self.video_rect(h, &screen),
            "lines": {"hint": lines_hint, "previous": self.previous(), "latest": self.latest()},
        });
        if self.last.as_ref() != Some(&state) {
            self.last = Some(state.clone());
            h.tell("captions", json!({"state": state}));
        }
        // In the island (placement "island"): its live activity (Island.activities' captions,
        // LiveInfo's title/detail, the open card's last four lines)
        let mut lines: Vec<String> = (0..self.lines.len()).map(|i| self.line(i)).collect();
        if !self.partial.is_empty() {
            lines.push(self.partial.clone());
        }
        let n = lines.len();
        let lines: Vec<String> = if n > 4 { lines[n - 4..].to_vec() } else { lines };
        h.set_state(
            "livecaptions",
            json!({"on": Self::enabled(h) && Self::placement(h) == "island", "ready": ready, "error": self.error, "latest": self.latest(), "previous": self.previous(), "lines": lines, "hint": lines_hint}),
        );
    }
}

impl Service for CaptionsSvc {
    fn name(&self) -> &'static str {
        "Captions"
    }
    fn calls(&self) -> &'static [&'static str] {
        &["captions"]
    }
    fn ipc_targets(&self) -> &'static [&'static str] {
        &["captions"]
    }
    fn start(&mut self, h: &mut Host) {
        h.st.shell.want("clients");
        self.refresh(h);
        self.follow(h);
    }
    fn config_changed(&mut self, h: &mut Host) {
        self.follow(h);
    }
    fn outputs_changed(&mut self, h: &mut Host) {
        self.last = None;
        self.send(h);
    }
    fn call(&mut self, h: &mut Host, _call: &str, args: &Value) {
        match args[0].as_str().unwrap_or("") {
            "off" => util::cfg_set("captions.enabled", json!(false)),
            // the shortcut (Super+Alt+C by default), as the IPC one
            "toggle" => util::cfg_set("captions.enabled", json!(!Self::enabled(h))),
            "place" => {
                if let (Some(x), Some(y)) = (args[1].as_f64(), args[2].as_f64()) {
                    util::cfg_set("captions.barX", json!(x.max(0.0).round() as i64));
                    util::cfg_set("captions.barY", json!(y.max(0.0).round() as i64));
                }
            }
            "state" => {
                // (a surface asks again: it just started)
                self.last = None;
                self.send(h);
            }
            // Settings -> Accessibility: setting it up is Dictation's
            "download" => h.ask("dictation.download", json!(["tinyasr", "false", Self::language_set(h)])),
            "refresh" => self.refresh(h),
            _ => {}
        }
    }
    fn ipc(&mut self, h: &mut Host, _target: &str, func: &str, args: &[String]) -> Option<String> {
        match func {
            "toggle" => util::cfg_set("captions.enabled", json!(!Self::enabled(h))),
            "on" => util::cfg_set("captions.enabled", json!(true)),
            "off" => util::cfg_set("captions.enabled", json!(false)),
            // (to see how they look: captions demo "a sentence" "the next")
            "demo" => {
                self.lines = vec![args.first().cloned().unwrap_or_default()];
                self.next_id += 1;
                self.ids = vec![self.next_id];
                self.partial = args.get(1).cloned().unwrap_or_default();
                self.quiet = false;
                self.send(h);
            }
            _ => {}
        }
        None
    }
    fn message(&mut self, h: &mut Host, msg: Box<dyn std::any::Any + Send>) {
        let msg = match msg.downcast::<Status>() {
            Ok(s) => {
                self.info = s.0;
                return self.follow(h);
            }
            Err(m) => m,
        };
        let msg = match msg.downcast::<Line>() {
            Ok(l) => {
                let Ok(m) = serde_json::from_str::<Value>(&l.0) else { return };
                if let Some(p) = m["partial"].as_str() {
                    self.partial = p.into();
                    self.quiet = false;
                } else if let Some(f) = m["final"].as_str() {
                    self.partial.clear();
                    if !f.is_empty() {
                        self.error.clear();
                        self.fails = 0;
                        self.next_id += 1;
                        self.lines.push(f.into());
                        self.ids.push(self.next_id);
                        let n = self.lines.len();
                        // (four kept: the island's card shows the last four, the bar two)
                        if n > 4 {
                            self.lines.drain(..n - 4);
                            self.ids.drain(..n - 4);
                        }
                        if lt::captions_need(h.cfg()) {
                            self.batch.push(self.next_id, f, tessera_core::util::now_ms());
                            self.tr_flush(h);
                        }
                    }
                    self.quiet = false;
                } else if m["quiet"].as_bool().unwrap_or(false) {
                    self.quiet = true;
                } else if let Some(e) = m["error"].as_str().filter(|e| !e.is_empty()) {
                    self.error = e.into();
                }
                return self.send(h);
            }
            Err(m) => m,
        };
        let msg = match msg.downcast::<Ended>() {
            Ok(e) => {
                if self.kept.reap_if(e.0) {
                    // (KeptProcess: started again if still wanted, after a
                    // pause that grows while it keeps failing at once)
                    let quick = tessera_core::util::now_ms() - self.started_at < 60_000;
                    self.fails = if quick { self.fails + 1 } else { 0 };
                    match retry_after(self.fails) {
                        Some(ms) => util::later(h.sender("Captions"), ms, Box::new(Retry)),
                        None => {
                            if self.error.is_empty() {
                                self.error = "Live captions stopped: they kept failing to start".into();
                            }
                            self.send(h);
                        }
                    }
                }
                return;
            }
            Err(m) => m,
        };
        let msg = match msg.downcast::<Tr>() {
            Ok(t) => return self.tr_message(h, *t),
            Err(m) => m,
        };
        if msg.is::<Flush>() {
            return self.tr_flush(h);
        }
        if msg.downcast::<Retry>().is_ok() {
            self.follow(h);
        }
    }
    fn quit(&mut self, _h: &mut Host) {
        self.kept.stop();
    }
}
