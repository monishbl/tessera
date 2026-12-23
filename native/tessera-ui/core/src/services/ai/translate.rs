//! Live Translate: text into the person's language, for Circle to Search's
//! Translate (the circled text laid over the picture) and Live captions'
//! "Translate captions" (RUST-ONLY.md, "Live Translate").
//!
//! Local first, cloud second (the feature wave's rule):
//!   1. a model on this computer: one of the person's own models that runs
//!      here (Ollama, or an endpoint on localhost), else any model pulled into
//!      Ollama (`/api/tags` on ai.ollamaUrl): nothing leaves the computer and
//!      nothing is asked;
//!   2. else the model chosen in Settings → AI (the sidebar's), after asking
//!      ("Send to <model>?"; translate.noAskCircle / noAskCaptions turn the
//!      asking off, per feature);
//!   3. else translate-shell (`trans`, Google Translate's web service), after
//!      asking the same way;
//!   4. else nothing: set up AI.
//! Text from an app the person marked private (ai.privateApps: window
//! classes) never goes to 2 or 3.
//!
//! The target is translate.target, "" for the system's language
//! (locale::system_language). Everything here blocks: run it on a thread.

use super::keys::Keys;
use super::{ollama, private};
use super::models::{self, Model, Opts, Settings};
use serde_json::{json, Value};
use std::sync::atomic::AtomicU64;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// The languages offered (code, English name): the codes translate-shell
/// and Whisper use
pub const LANGUAGES: &[(&str, &str)] = &[
    ("en", "English"), ("ar", "Arabic"), ("bn", "Bengali"), ("zh", "Chinese (Simplified)"), ("zh-TW", "Chinese (Traditional)"), ("cs", "Czech"),
    ("da", "Danish"), ("nl", "Dutch"), ("fi", "Finnish"), ("fr", "French"), ("de", "German"), ("el", "Greek"), ("he", "Hebrew"), ("hi", "Hindi"),
    ("hu", "Hungarian"), ("id", "Indonesian"), ("it", "Italian"), ("ja", "Japanese"), ("ko", "Korean"), ("ms", "Malay"), ("no", "Norwegian"),
    ("fa", "Persian"), ("pl", "Polish"), ("pt", "Portuguese"), ("ro", "Romanian"), ("ru", "Russian"), ("es", "Spanish"), ("sv", "Swedish"),
    ("ta", "Tamil"), ("te", "Telugu"), ("th", "Thai"), ("tr", "Turkish"), ("uk", "Ukrainian"), ("ur", "Urdu"), ("vi", "Vietnamese"),
];

/// A language's English name ("de" → German); an unknown code as it is
pub fn language_name(code: &str) -> String {
    let c = if code == "nb" { "no" } else if code == "zh-CN" { "zh" } else { code };
    match LANGUAGES.iter().find(|l| l.0 == c) {
        Some(l) => l.1.trim_end_matches(" (Simplified)").to_string(),
        None if code.is_empty() => "English".into(),
        None => code.to_string(),
    }
}

/// Where translations go: translate.target, else the system's language
pub fn target(cfg: &Value) -> String {
    let t = cfg["translate"]["target"].as_str().unwrap_or("").trim().to_string();
    if t.is_empty() { crate::locale::system_language() } else { t }
}

// (whether to ask before the text leaves, and the words: the one cloud ask,
// cloud_ask.rs; Circle to Search's and captions' "Don't ask again" are
// translate.noAskCircle and translate.noAskCaptions there)

/// Captions are translated as they come (Settings → Accessibility)
pub fn captions_on(cfg: &Value) -> bool {
    cfg["captions"]["translate"].as_bool().unwrap_or(false)
}

/// The focused window's class (Hyprland), for private::is_private
pub fn active_class() -> String {
    crate::services::hypr::request("j/activewindow").ok().and_then(|s| serde_json::from_str::<Value>(&s).ok()).and_then(|v| v["class"].as_str().map(str::to_string)).unwrap_or_default()
}

/// What translates
#[derive(Clone, Debug, PartialEq)]
pub enum Route {
    /// a model on this computer: nothing leaves it, nothing is asked
    Local(Model),
    /// the person's chosen model elsewhere: asked first
    Cloud(Model),
    /// translate-shell (Google Translate's web service): asked first
    Web,
    /// nothing to translate with
    None,
}

impl Route {
    /// Who translates, as shown ("Llama 3.2", "Google Translate")
    pub fn name(&self) -> String {
        match self {
            Route::Local(m) | Route::Cloud(m) => m.name.clone(),
            Route::Web => "Google Translate".into(),
            Route::None => String::new(),
        }
    }
    /// The text would leave this computer
    pub fn leaves(&self) -> bool {
        matches!(self, Route::Cloud(_) | Route::Web)
    }
    /// The question before it does: the one cloud ask's words
    pub fn ask(&self) -> String {
        super::cloud_ask::question(&self.name())
    }
    /// "on this computer" / "with Claude"
    pub fn credit(&self) -> String {
        match self {
            Route::Local(m) => format!("{} on this computer", m.name),
            Route::None => String::new(),
            r => format!("with {}", r.name()),
        }
    }
}

/// What there is to translate with
pub struct Avail<'a> {
    /// the person's models (Settings → AI)
    pub models: &'a [Model],
    /// the chosen one's key (ai.model)
    pub chosen: &'a str,
    /// the models pulled into Ollama (empty: none, or it isn't running)
    pub pulled: &'a [String],
    /// the pulled model chosen for Live Translate, else the default local
    /// model (Settings → AI & Sidebar → Models; "" none chosen)
    pub wanted: &'a str,
    /// where Ollama is (`ai.ollamaUrl`; "" the default)
    pub ollama_url: &'a str,
    /// translate-shell is installed
    pub trans: bool,
    /// the text is from an app marked private: nothing goes out
    pub private: bool,
}

/// The route: local first, cloud fallback (the module's comment)
pub fn route(a: &Avail) -> Route {
    let runs_here = |m: &Model| ollama::runs_here(m, a.ollama_url);
    let here = |m: &&Model| runs_here(m) && (m.provider != "ollama" || !m.endpoint.is_empty() || a.pulled.iter().any(|p| ollama::same_tag(p, &m.id)));
    // 0. the model chosen for it (or the default one), when it's pulled
    if let Some(id) = a.pulled.iter().find(|p| !a.wanted.is_empty() && ollama::same_tag(p, a.wanted)) {
        return Route::Local(ollama::as_model(id));
    }
    // 1. the person's own model on this computer: the chosen one, else the first
    let chosen = a.models.iter().find(|m| m.key == a.chosen);
    if let Some(m) = chosen.filter(here).or_else(|| a.models.iter().find(here)) {
        return Route::Local(m.clone());
    }
    // …or the pulled model best at translating
    if let Some(id) = ollama::pick(a.pulled, &[], ollama::TRANSLATE_FAMILIES) {
        return Route::Local(ollama::as_model(&id));
    }
    if a.private {
        return Route::None;
    }
    // 2. the chosen model (the sidebar's: the chosen, else the first)
    if let Some(m) = chosen.or(a.models.first()).filter(|m| m.configured() && !runs_here(m)) {
        return Route::Cloud(m.clone());
    }
    // 3. translate-shell
    if a.trans {
        return Route::Web;
    }
    Route::None
}

/// Ask before the text goes: only when it would leave the computer, the
/// feature's "Don't ask again" is off and it wasn't said yes to already (the
/// one cloud ask: cloud_ask.rs)
pub fn needs_ask(cfg: &Value, f: super::cloud_ask::Feature, r: &Route, said_yes: bool) -> bool {
    r.leaves() && super::cloud_ask::needs_ask_web(cfg, f, said_yes)
}

/// The route now (blocking: Ollama is asked, $PATH looked at). `class`: the
/// window the text is from, for private::is_private ("" none)
pub fn resolve(cfg: &Value, class: &str) -> Route {
    let list = models::read(&cfg["ai"]["models"]);
    let url = ollama::base(cfg);
    let pulled = ollama::pulled(&url).unwrap_or_default();
    let wanted = ollama::preferred(cfg, ollama::Feature::Translate);
    route(&Avail {
        models: &list,
        chosen: cfg["ai"]["model"].as_str().unwrap_or(""),
        pulled: &pulled,
        wanted: &wanted,
        ollama_url: &url,
        trans: crate::util::on_path("trans"),
        private: private::is_private(cfg, class),
    })
}


/// The system prompt for a translation into `lang` (its English name)
pub fn system_prompt(lang: &str) -> String {
    format!(
        "You translate text into {lang}. Reply with the translation only: no notes, no quotes, no explanations. Keep names, numbers, links and code as they are. Text already in {lang} stays as it is."
    )
}

/// The message for these texts: one as it is, several numbered
pub fn user_prompt(texts: &[String], lang: &str) -> String {
    if texts.len() == 1 {
        return format!("Translate into {lang}:\n\n{}", texts[0].trim());
    }
    let mut s = format!("Translate each numbered item into {lang}. Reply with the same numbers, one item per line, as \"1. translation\".\n\n");
    for (i, t) in texts.iter().enumerate() {
        s += &format!("{}. {}\n", i + 1, t.split_whitespace().collect::<Vec<_>>().join(" "));
    }
    s
}

/// A reply without a thinking model's <think>…</think>
fn unthink(reply: &str) -> String {
    let mut s = reply.to_string();
    while let Some(a) = s.find("<think>") {
        match s[a..].find("</think>") {
            Some(b) => s.replace_range(a..a + b + "</think>".len(), ""),
            None => s.truncate(a),
        }
    }
    s.trim().to_string()
}

/// "12. text" / "12) text" / "[12] text": (12, text)
fn numbered(line: &str) -> Option<(usize, &str)> {
    let l = line.trim_start().trim_start_matches('[');
    let digits = l.chars().take_while(char::is_ascii_digit).count();
    if digits == 0 {
        return None;
    }
    let n: usize = l[..digits].parse().ok()?;
    let rest = &l[digits..];
    let rest = rest.strip_prefix(['.', ')', ']', ':'])?;
    Some((n, rest.trim()))
}

/// The reply as one translation per text (None: that one didn't come back)
pub fn parse_reply(reply: &str, n: usize) -> Vec<Option<String>> {
    let reply = unthink(reply);
    let strip = |s: &str| s.trim().trim_matches('"').trim_matches('“').trim_matches('”').trim().to_string();
    if n == 1 {
        let t = strip(&reply);
        return vec![if t.is_empty() { None } else { Some(t) }];
    }
    let mut out: Vec<Option<String>> = vec![None; n];
    let mut at: Option<usize> = None;
    for line in reply.lines() {
        if let Some((k, text)) = numbered(line) {
            // (a number past the last: not one of ours, nor what follows it)
            at = (1..=n).contains(&k).then(|| k - 1);
            if let Some(i) = at {
                out[i] = Some(strip(text));
            }
        } else if let (Some(i), t) = (at, line.trim()) {
            if !t.is_empty() {
                let cur = out[i].take().unwrap_or_default();
                out[i] = Some(if cur.is_empty() { strip(t) } else { format!("{cur} {}", strip(t)) });
            }
        }
    }
    out
}

/// A model's credential, looked up in the keyring once a while (blocking)
fn credential(m: &Model) -> Result<String, String> {
    static KEYS: Mutex<Option<(Instant, Keys)>> = Mutex::new(None);
    if m.auth == "none" {
        return Ok(String::new());
    }
    let cred = models::credential_provider(m);
    let mut g = KEYS.lock().unwrap_or_else(|e| e.into_inner());
    let fresh = g.as_ref().is_some_and(|(at, k)| at.elapsed() < Duration::from_secs(300) && k.has(&cred, &m.key));
    if !fresh {
        let mut slots: Vec<String> = super::keys::SLOTS.iter().map(|s| s.to_string()).collect();
        slots.push(m.key.clone());
        *g = Some((Instant::now(), Keys::load(&slots)));
    }
    let ks = &g.as_ref().unwrap().1;
    if !ks.has(&cred, &m.key) {
        return Err(format!("Add your {} {} in Settings → AI, then try again.", models::provider_name(&m.provider), models::credential_label(m).to_lowercase()));
    }
    Ok(ks.get(&cred, &m.key))
}

/// translate-shell's code for a language
fn trans_code(code: &str) -> &str {
    if code == "zh" { "zh-CN" } else { code }
}

/// Translate these texts into `target` (a code) by this route: one
/// translation per text, the text itself where none came back. Blocking.
pub fn run(r: &Route, texts: &[String], target: &str, cfg: &Value) -> Result<Vec<String>, String> {
    if texts.is_empty() {
        return Ok(Vec::new());
    }
    let lang = language_name(target);
    let back = |got: Vec<Option<String>>| -> Vec<String> { got.into_iter().zip(texts).map(|(t, src)| t.unwrap_or_else(|| src.clone())).collect() };
    match r {
        Route::None => Err("Set up AI in Settings → AI to translate.".into()),
        Route::Web => {
            let mut out = Vec::new();
            for t in texts {
                // (no time limit of its own: a dead connection held this thread for good)
                let o = std::process::Command::new("timeout").args(["30", "trans", "-brief", "-no-ansi", "-t", trans_code(target), "--", t]).stdin(std::process::Stdio::null()).stderr(std::process::Stdio::null()).output();
                match o {
                    Ok(o) if o.status.success() && !o.stdout.is_empty() => out.push(Some(String::from_utf8_lossy(&o.stdout).trim().to_string())),
                    _ => return Err("Couldn't translate. Check your internet connection, then try again.".into()),
                }
            }
            Ok(back(out))
        }
        Route::Local(m) | Route::Cloud(m) => {
            let key = credential(m)?;
            let opts = Opts { system: system_prompt(&lang), max_tokens: Some(4096), thinking: Some(false), effort: Some("low".into()) };
            let turns = [json!({"role": "user", "text": user_prompt(texts, &lang)})];
            let req = models::build_request(m, &turns, &opts, &Settings::from(&cfg["ai"]), &key)?;
            let (tx, rx) = std::sync::mpsc::channel();
            let cancel = Arc::new(AtomicU64::new(1));
            super::stream(req, models::protocol(m).to_string(), 1, cancel.clone(), move |e| {
                let _ = tx.send(e);
            });
            let deadline = Instant::now() + Duration::from_secs(150);
            loop {
                let left = deadline.saturating_duration_since(Instant::now());
                match rx.recv_timeout(left) {
                    Ok(super::Event::Update { .. }) => continue,
                    Ok(super::Event::Done { status, parser, body, .. }) => {
                        if status == 200 && parser.error.is_empty() && !parser.text.trim().is_empty() {
                            return Ok(back(parse_reply(&parser.text, texts.len())));
                        }
                        let mut c = super::Chat::default();
                        c.model = m.clone();
                        return Err(if status == 200 && !parser.error.is_empty() { parser.error.clone() } else if status == 200 { "No translation came back. Try again.".into() } else { c.error_text(status, &body) });
                    }
                    Err(_) => {
                        cancel.store(0, std::sync::atomic::Ordering::SeqCst);
                        return Err(format!("{} took too long to answer. Try again.", m.name));
                    }
                }
            }
        }
    }
}

// ── Live captions: lines batched as they come ──────────────────────────

/// A batch goes once no line has come for this long…
pub const CAPTION_QUIET_MS: i64 = 600;
/// …or its first line has waited this long…
pub const CAPTION_MAX_WAIT_MS: i64 = 2000;
/// …or it holds this many
pub const CAPTION_MAX_BATCH: usize = 4;
/// Lines waiting while a slow model works: older ones stay untranslated
const CAPTION_BACKLOG: usize = 8;

/// The caption lines waiting to be translated (ids, so the answer finds
/// its lines), one batch at a time
#[derive(Debug, Default)]
pub struct Batcher {
    queue: Vec<(u64, String)>,
    first: i64,
    last: i64,
    busy: bool,
}

impl Batcher {
    /// A finished line came, at `now` (ms)
    pub fn push(&mut self, id: u64, text: &str, now: i64) {
        let text = text.trim();
        if text.is_empty() {
            return;
        }
        if self.queue.is_empty() {
            self.first = now;
        }
        self.last = now;
        self.queue.push((id, text.to_string()));
        if self.queue.len() > CAPTION_BACKLOG {
            self.queue.remove(0);
        }
    }
    /// How long until the batch should go (0: now); None while one is
    /// out or nothing waits
    pub fn wait(&self, now: i64) -> Option<i64> {
        if self.busy || self.queue.is_empty() {
            return None;
        }
        if self.queue.len() >= CAPTION_MAX_BATCH {
            return Some(0);
        }
        Some((CAPTION_QUIET_MS - (now - self.last)).min(CAPTION_MAX_WAIT_MS - (now - self.first)).max(0))
    }
    /// The batch, out (at most CAPTION_MAX_BATCH lines, the oldest first)
    pub fn take(&mut self) -> Vec<(u64, String)> {
        let n = self.queue.len().min(CAPTION_MAX_BATCH);
        let out: Vec<(u64, String)> = self.queue.drain(..n).collect();
        self.busy = !out.is_empty();
        out
    }
    /// The batch is back (translated or not)
    pub fn finished(&mut self, now: i64) {
        self.busy = false;
        // (what came meanwhile waits its own quiet from now)
        if !self.queue.is_empty() {
            self.first = self.first.max(now - CAPTION_MAX_WAIT_MS / 2);
        }
    }
    /// A batch not sent after all (waiting for the person's answer): first again
    pub fn put_back(&mut self, items: Vec<(u64, String)>, now: i64) {
        self.busy = false;
        let mut q = items;
        q.append(&mut self.queue);
        self.queue = q;
        self.first = now;
        self.last = now;
    }
    pub fn busy(&self) -> bool {
        self.busy
    }
    pub fn clear(&mut self) {
        *self = Batcher::default();
    }
}

/// Captions are worth translating: on, and not already in the target
/// (their spoken language set to it)
pub fn captions_need(cfg: &Value) -> bool {
    let spoken = cfg["captions"]["language"].as_str().unwrap_or("auto");
    captions_on(cfg) && spoken != target(cfg)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn model(provider: &str, id: &str, extra: Value) -> Model {
        let mut raw = json!({"provider": provider, "id": id, "name": id});
        if let (Some(o), Some(e)) = (raw.as_object_mut(), extra.as_object()) {
            o.extend(e.clone());
        }
        models::normalize(&raw)
    }

    fn avail<'a>(models: &'a [Model], chosen: &'a str, pulled: &'a [String], trans: bool) -> Avail<'a> {
        Avail { models, chosen, pulled, wanted: "", ollama_url: "", trans, private: false }
    }

    #[test]
    fn local_first_then_the_chosen_model_then_translate_shell() {
        let claude = model("anthropic", "claude-sonnet", json!({}));
        let llama = model("ollama", "llama3.2", json!({}));
        let pulled = vec!["nomic-embed-text:latest".to_string(), "llama3.2:latest".to_string()];
        // the person's Ollama model, pulled: local even when Claude is chosen
        let list = [claude.clone(), llama.clone()];
        assert_eq!(route(&avail(&list, &claude.key, &pulled, true)), Route::Local(llama.clone()));
        // Ollama not running: their Ollama model can't answer; the chosen cloud model
        assert_eq!(route(&avail(&list, &claude.key, &[], true)), Route::Cloud(claude.clone()));
        // no models of theirs, something pulled (not the embedding model)
        match route(&avail(&[], "", &pulled, true)) {
            Route::Local(m) => assert_eq!((m.provider.as_str(), m.id.as_str()), ("ollama", "llama3.2:latest")),
            r => panic!("{r:?}"),
        }
        // only an embedding model pulled: not a translator
        assert_eq!(route(&avail(&[], "", &["bge-m3".to_string()], true)), Route::Web);
        // nothing at all
        assert_eq!(route(&avail(&[], "", &[], false)), Route::None);
        // an OpenAI-compatible server on localhost counts as local
        let lm = model("custom", "qwen", json!({"endpoint": "http://127.0.0.1:1234/v1", "auth": "none"}));
        assert_eq!(route(&avail(&[claude.clone(), lm.clone()], &claude.key, &[], false)), Route::Local(lm));
        // a remote Ollama is somebody else's computer
        let far = model("ollama", "llama3", json!({"endpoint": "https://gpu.example.com"}));
        assert_eq!(route(&avail(&[far.clone()], &far.key, &["llama3".to_string()], false)), Route::Local(models::normalize(&json!({"provider": "ollama", "id": "llama3", "name": "Llama3"}))));
        assert_eq!(route(&avail(&[far.clone()], &far.key, &[], false)), Route::Cloud(far));
    }

    #[test]
    fn private_apps_never_leave_the_computer() {
        let claude = model("anthropic", "claude-sonnet", json!({}));
        let a = Avail { models: std::slice::from_ref(&claude), chosen: &claude.key, pulled: &[], wanted: "", ollama_url: "", trans: true, private: true };
        assert_eq!(route(&a), Route::None);
        let a = Avail { pulled: &["gemma3".to_string()], ..a };
        assert!(matches!(route(&a), Route::Local(_)));
        let cfg = json!({"ai": {"privateApps": ["org.keepassxc.KeePassXC", "Signal"]}});
        assert!(private::is_private(&cfg, "signal"));
        assert!(!private::is_private(&cfg, "firefox"));
        assert!(!private::is_private(&json!({}), "signal"));
        // (password managers, always)
        assert!(private::is_private(&json!({}), "org.keepassxc.KeePassXC"));
    }

    #[test]
    fn only_the_cloud_is_asked_about() {
        let claude = model("anthropic", "claude-sonnet", json!({}));
        let local = Route::Local(model("ollama", "gemma3", json!({})));
        use super::super::cloud_ask::Feature;
        let none = json!({});
        assert!(!needs_ask(&none, Feature::CircleTranslate, &local, false));
        assert!(needs_ask(&none, Feature::CircleTranslate, &Route::Cloud(claude.clone()), false));
        assert!(!needs_ask(&json!({"translate": {"noAskCircle": true}}), Feature::CircleTranslate, &Route::Cloud(claude.clone()), false));
        assert!(needs_ask(&json!({"translate": {"noAskCircle": true}}), Feature::Captions, &Route::Cloud(claude.clone()), false));
        assert!(!needs_ask(&none, Feature::Captions, &Route::Cloud(claude), true));
        assert!(needs_ask(&none, Feature::Captions, &Route::Web, false));
        // (the one ask's words)
        assert_eq!(Route::Web.ask(), "Send to Google Translate?");
        assert_eq!(local.credit(), "gemma3 on this computer");
    }

    #[test]
    fn pulled_models_and_names() {
        // (the pulled model best at translating: ollama.rs's pick, with its families)
        let p: Vec<String> = ["phi3", "mistral:7b", "aya-expanse:8b"].iter().map(|s| s.to_string()).collect();
        match route(&avail(&[], "", &p, false)) {
            Route::Local(m) => assert_eq!((m.id.as_str(), m.name.as_str()), ("aya-expanse:8b", "Aya-expanse 8b")),
            r => panic!("{r:?}"),
        }
        // (the one chosen for Live Translate, or the default local model, first when it's pulled)
        let claude = model("anthropic", "claude-sonnet", json!({}));
        let llama = model("ollama", "llama3.2", json!({}));
        let pulled = vec!["llama3.2:latest".to_string(), "phi3:latest".to_string()];
        let list = [claude.clone(), llama.clone()];
        let a = Avail { wanted: "phi3", ..avail(&list, &llama.key, &pulled, false) };
        assert_eq!(route(&a), Route::Local(ollama::as_model("phi3:latest")));
        // (not pulled: as before)
        let a = Avail { wanted: "gemma2:2b", ..avail(&list, &llama.key, &pulled, false) };
        assert_eq!(route(&a), Route::Local(llama));
        // (an Ollama elsewhere: none of it runs here)
        let a = Avail { ollama_url: "http://10.0.0.2:11434", ..avail(&list, &claude.key, &[], false) };
        assert_eq!(route(&a), Route::Cloud(claude));
        assert_eq!(language_name("de"), "German");
        assert_eq!(language_name("zh"), "Chinese");
        assert_eq!(language_name("zh-TW"), "Chinese (Traditional)");
        assert_eq!(language_name("xx"), "xx");
        assert_eq!(target(&json!({"translate": {"target": "ja"}})), "ja");
    }

    #[test]
    fn replies_come_back_one_per_text() {
        assert_eq!(parse_reply("<think>hmm</think>\n\"Bonjour\"", 1), vec![Some("Bonjour".to_string())]);
        let r = parse_reply("Here you go:\n1. Hello\n2) The station\nis closed\n[3] Exit\n4. ignored", 3);
        assert_eq!(r, vec![Some("Hello".into()), Some("The station is closed".into()), Some("Exit".into())]);
        assert_eq!(parse_reply("1. only one", 2), vec![Some("only one".into()), None]);
        let p = user_prompt(&["Guten\nTag".into(), "Ausgang".into()], "English");
        assert!(p.ends_with("1. Guten Tag\n2. Ausgang\n"), "{p}");
        assert!(user_prompt(&["Hallo".into()], "English").ends_with("\n\nHallo"));
    }

    #[test]
    fn caption_lines_go_in_small_batches() {
        let mut b = Batcher::default();
        assert_eq!(b.wait(0), None);
        b.push(1, "Hola.", 1000);
        // waits for quiet…
        assert_eq!(b.wait(1000), Some(CAPTION_QUIET_MS));
        b.push(2, "¿Qué tal?", 1400);
        assert_eq!(b.wait(1500), Some(CAPTION_QUIET_MS - 100));
        // …but not past the first line's longest wait
        b.push(3, "Bien.", 2800);
        assert_eq!(b.wait(2900), Some(100));
        // a full batch goes at once
        b.push(4, "Gracias.", 2950);
        assert_eq!(b.wait(2950), Some(0));
        let out = b.take();
        assert_eq!(out.iter().map(|o| o.0).collect::<Vec<_>>(), vec![1, 2, 3, 4]);
        // one at a time
        b.push(5, "Adiós.", 3000);
        assert_eq!(b.wait(5000), None);
        b.finished(5000);
        assert_eq!(b.wait(5000), Some(0));
        // empty lines don't count; a put-back batch goes first
        b.push(6, "  ", 5000);
        let five = b.take();
        b.push(7, "Otra.", 5100);
        b.put_back(five, 5200);
        assert_eq!(b.take().iter().map(|o| o.0).collect::<Vec<_>>(), vec![5, 7]);
        // a slow model: the backlog keeps the newest
        let mut b = Batcher::default();
        for i in 0..20 {
            b.push(i, "x", 0);
        }
        assert_eq!(b.take()[0].0, 20 - CAPTION_BACKLOG as u64);
    }

    #[test]
    fn captions_in_the_target_language_stay_as_they_are() {
        assert!(!captions_need(&json!({"captions": {"translate": false}})));
        assert!(captions_need(&json!({"captions": {"translate": true, "language": "es"}, "translate": {"target": "en"}})));
        assert!(!captions_need(&json!({"captions": {"translate": true, "language": "en"}, "translate": {"target": "en"}})));
    }
}
