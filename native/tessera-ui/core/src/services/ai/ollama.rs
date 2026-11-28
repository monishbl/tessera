//! Ollama on this computer (localhost:11434, `ai.ollamaUrl`): the one client
//! every AI feature uses (the assistant, Live Translate, the digest, text
//! actions) and Settings → AI & Sidebar → Models manages it with.
//!   - is it there: `version` (/api/version), `is_local`;
//!   - which models it has: `tags` (/api/tags, chat models), `tags_all`
//!     (embedding ones too), `pulled` (names, kept 30 s, for the features
//!     that only ask what's there), `show` (/api/show: family, size,
//!     quantisation, whether it can use tools);
//!   - a chat turn with tools (/api/chat; streamed, `chat_stream`, so the words show as they come;
//!     `warm` reads the system prompt ahead; the answers are short
//!     and each turn may be a tool call);
//!   - a model's download (/api/pull, its progress streamed a line at a
//!     time) and its removal (/api/delete);
//!   - which model a feature uses (`Feature`, `preferred`, `pick`): its own
//!     choice, else the default local model (`ai.localModel`), else what
//!     suits it best of what's pulled;
//!   - whether one of the person's models runs here (`runs_here`);
//!   - the models offered for download (`CATALOG`) and whether each fits
//!     this computer's memory (`fit`, `suggest`) and disk (`disk_ok`).
//! Plain HTTP to this computer: no keys, no TLS.
//!
//! The parsing is apart from the requests (tested below): a reply's text and
//! tool calls, the tags list, a model's details, the pull's progress over its
//! layers, a delete's answer.

use super::models::{self, Model};
use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Read};
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// The model offered on first use: one model for chat, tools and the
/// screen. Gemma 4 E4B (quantization-aware, 6.2 GB): the 28 Nov benchmark's
/// best on the laptop, every tool call right, the fastest answers and looks,
/// no made-up actions (~/tessera-verify/ai-best/models.md). Before it,
/// qwen3:4b-instruct with gemma3:4b for looks, and before that qwen2.5:3b
pub const DEFAULT_MODEL: &str = "gemma4:e4b-it-qat";
pub const DEFAULT_MODEL_LABEL: &str = "Gemma 4 E4B";
pub const DEFAULT_MODEL_GB: f32 = 6.2;

/// The assistant's model when none is chosen, best first: the default, then
/// the others that use tools well (the old default first, so a computer
/// that has only it keeps it)
pub const ASSISTANT_ORDER: &[&str] = &[DEFAULT_MODEL, "qwen3:4b-instruct", "qwen3-vl:4b-instruct", "qwen3.5:4b", "qwen2.5:3b", "qwen2.5:7b", "llama3.2:3b", "phi4-mini", "qwen3:4b", "llama3.2:1b"];

/// What `pick` is asked for the assistant: its choice, then ASSISTANT_ORDER
pub fn assistant_wanted(pref: &str) -> Vec<&str> {
    let mut v = vec![pref];
    v.extend(ASSISTANT_ORDER.iter().copied());
    v
}

/// The server (`ai.ollamaUrl`, Settings → AI), without a trailing slash
pub fn base(cfg: &Value) -> String {
    let b = cfg["ai"]["ollamaUrl"].as_str().unwrap_or("http://localhost:11434").trim().trim_end_matches('/').to_string();
    if b.is_empty() {
        "http://localhost:11434".into()
    } else {
        b
    }
}

/// Only this computer (localhost, 127.x.x.x, [::1]): the features' requests
/// never leave it this way
pub fn is_local(base: &str) -> bool {
    let b = base.trim();
    if b.contains("://") {
        models::is_local(b)
    } else {
        models::is_local(&format!("http://{b}"))
    }
}

fn agent(timeout: Duration) -> ureq::Agent {
    ureq::Agent::config_builder().http_status_as_error(false).timeout_connect(Some(Duration::from_secs(3))).timeout_global(Some(timeout)).build().into()
}

fn read_body(r: impl Read, most: u64) -> String {
    let mut s = String::new();
    let _ = r.take(most).read_to_string(&mut s);
    s
}

fn get(url: &str, timeout: Duration) -> Result<(u16, String), String> {
    let resp = agent(timeout).get(url).call().map_err(|e| e.to_string())?;
    let status = resp.status().as_u16();
    Ok((status, read_body(resp.into_body().into_reader(), 4 << 20)))
}

fn post(url: &str, body: &Value, timeout: Duration) -> Result<(u16, String), String> {
    let resp = agent(timeout).post(url).header("Content-Type", "application/json").send(serde_json::to_vec(body).unwrap_or_default()).map_err(|e| e.to_string())?;
    let status = resp.status().as_u16();
    Ok((status, read_body(resp.into_body().into_reader(), 4 << 20)))
}

/// The server's version (None: it isn't running there)
pub fn version(base: &str) -> Option<String> {
    let (status, body) = get(&format!("{base}/api/version"), Duration::from_secs(3)).ok()?;
    if status != 200 {
        return None;
    }
    let v: Value = serde_json::from_str(&body).ok()?;
    Some(v["version"].as_str().unwrap_or("").to_string())
}

/// A model Ollama has
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Local {
    pub name: String,
    pub bytes: u64,
    /// "3.1B"
    pub params: String,
    /// "qwen2", "llama"
    pub family: String,
    /// "Q4_K_M"
    pub quant: String,
    /// for embeddings (or another job): it can't answer
    pub embedding: bool,
}

/// A model that answers: not one for embeddings, reranking or speech
pub fn usable(name: &str) -> bool {
    let n = name.to_lowercase();
    !["embed", "bge", "minilm", "rerank", "whisper"].iter().any(|x| n.contains(x))
}

/// /api/tags's answer: every model, the ones that can't answer marked, by name
pub fn parse_tags_all(body: &str) -> Vec<Local> {
    let v: Value = serde_json::from_str(body).unwrap_or(Value::Null);
    let mut out: Vec<Local> = v["models"]
        .as_array()
        .map(|l| {
            l.iter()
                .filter_map(|m| {
                    let name = m["name"].as_str().or_else(|| m["model"].as_str())?.to_string();
                    let d = &m["details"];
                    let family = d["family"].as_str().unwrap_or("").to_string();
                    Some(Local {
                        embedding: !usable(&name) || family.contains("bert"),
                        bytes: m["size"].as_u64().unwrap_or(0),
                        params: d["parameter_size"].as_str().unwrap_or("").to_string(),
                        quant: d["quantization_level"].as_str().unwrap_or("").to_string(),
                        family,
                        name,
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    out.sort_by(|a, b| a.name.cmp(&b.name));
    out
}

/// /api/tags's answer: the models that can answer
pub fn parse_tags(body: &str) -> Vec<Local> {
    parse_tags_all(body).into_iter().filter(|m| !m.embedding).collect()
}

/// The models that can answer
pub fn tags(base: &str) -> Result<Vec<Local>, String> {
    Ok(tags_all(base)?.into_iter().filter(|m| !m.embedding).collect())
}

/// Every model, embedding ones too (Settings' list: they can be deleted)
pub fn tags_all(base: &str) -> Result<Vec<Local>, String> {
    let (status, body) = get(&format!("{base}/api/tags"), Duration::from_secs(5))?;
    if status != 200 {
        return Err(format!("Ollama answered {status}"));
    }
    Ok(parse_tags_all(&body))
}

/// What `pulled` read last: (server, when, its answer)
static PULLED: Mutex<Option<(String, Instant, Option<Vec<String>>)>> = Mutex::new(None);

/// The names of the models pulled (all of them; `pick` leaves out the ones
/// that can't answer), None when Ollama isn't running or isn't on this
/// computer. Kept 30 s, with short timeouts: the features ask as they
/// start. Blocking: call it off the UI thread
pub fn pulled(base: &str) -> Option<Vec<String>> {
    let base = base.trim().trim_end_matches('/');
    if !is_local(base) {
        return None;
    }
    if let Some((u, at, v)) = PULLED.lock().unwrap_or_else(|e| e.into_inner()).as_ref() {
        if u == base && at.elapsed() < Duration::from_secs(30) {
            return v.clone();
        }
    }
    let a: ureq::Agent = ureq::Agent::config_builder()
        .http_status_as_error(false)
        .timeout_connect(Some(Duration::from_millis(400)))
        .timeout_global(Some(Duration::from_millis(1500)))
        .build()
        .into();
    let v = match a.get(&format!("{base}/api/tags")).call() {
        Ok(r) if r.status().as_u16() == 200 => Some(parse_tags_all(&read_body(r.into_body().into_reader(), 1 << 20)).into_iter().map(|m| m.name).collect()),
        _ => None,
    };
    *PULLED.lock().unwrap_or_else(|e| e.into_inner()) = Some((base.to_string(), Instant::now(), v.clone()));
    v
}

/// What `pulled` kept is forgotten (a model came or went)
pub fn forget_pulled() {
    *PULLED.lock().unwrap_or_else(|e| e.into_inner()) = None;
}

/// What /api/show says about a model
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Details {
    pub family: String,
    pub params: String,
    pub quant: String,
    /// it can use tools (the assistant needs that); None: the server didn't say
    pub tools: Option<bool>,
    pub vision: bool,
    /// the longest conversation it takes, in tokens (0: not said)
    pub context: u64,
}

/// /api/show's answer
pub fn parse_show(body: &str) -> Details {
    let v: Value = serde_json::from_str(body).unwrap_or(Value::Null);
    let d = &v["details"];
    let caps: Option<Vec<String>> = v["capabilities"].as_array().map(|l| l.iter().filter_map(|c| c.as_str().map(str::to_lowercase)).collect());
    // (older servers list no capabilities: a template that takes tools can use them)
    let tools = match &caps {
        Some(c) => Some(c.iter().any(|x| x == "tools")),
        None => v["template"].as_str().map(|t| t.contains(".Tools")),
    };
    let context = v["model_info"].as_object().and_then(|o| o.iter().find(|(k, _)| k.ends_with(".context_length")).and_then(|(_, n)| n.as_u64())).unwrap_or(0);
    Details {
        family: d["family"].as_str().unwrap_or("").to_string(),
        params: d["parameter_size"].as_str().unwrap_or("").to_string(),
        quant: d["quantization_level"].as_str().unwrap_or("").to_string(),
        tools,
        vision: caps.as_ref().is_some_and(|c| c.iter().any(|x| x == "vision")),
        context,
    }
}

pub fn show(base: &str, name: &str) -> Result<Details, String> {
    let (status, body) = post(&format!("{base}/api/show"), &json!({"model": name}), Duration::from_secs(5))?;
    if status != 200 {
        return Err(error_of(status, &body));
    }
    Ok(parse_show(&body))
}

/// An answer's error in words ({"error": "…"}, else the status)
pub fn error_of(status: u16, body: &str) -> String {
    serde_json::from_str::<Value>(body).ok().and_then(|v| v["error"].as_str().map(String::from)).filter(|e| !e.is_empty()).unwrap_or_else(|| format!("Ollama answered {status}."))
}

/// /api/delete's answer: Ok, or why not
pub fn parse_delete(status: u16, body: &str) -> Result<(), String> {
    match status {
        200 => Ok(()),
        404 => Err("That model isn't there any more.".into()),
        s => Err(error_of(s, body)),
    }
}

/// Remove a pulled model (DELETE /api/delete). Blocking
pub fn delete(base: &str, name: &str) -> Result<(), String> {
    if !name_ok(name) {
        return Err("That isn't a model name.".into());
    }
    if !is_local(base) {
        return Err(format!("Ollama at {base} isn't on this computer."));
    }
    let resp = agent(Duration::from_secs(30))
        .delete(&format!("{base}/api/delete"))
        .header("Content-Type", "application/json")
        .force_send_body()
        .send(serde_json::to_vec(&json!({"model": name})).unwrap_or_default())
        .map_err(|e| format!("Couldn't reach Ollama: {e}"))?;
    let status = resp.status().as_u16();
    let body = read_body(resp.into_body().into_reader(), 64 << 10);
    forget_pulled();
    parse_delete(status, &body)
}

/// A model name Ollama could have ("qwen2.5:3b", "library/llama3.2:latest",
/// "hf.co/user/repo:Q4_K_M"): nothing a command line or a path could misread
pub fn name_ok(n: &str) -> bool {
    !n.is_empty() && n.len() <= 120 && !n.starts_with(['-', '/', '.']) && !n.contains("..") && n.chars().all(|c| c.is_ascii_alphanumeric() || "._:-/".contains(c))
}

// ── Which model a feature uses ──────────────────────────────────────────

/// The features that use a model on this computer, each with its own
/// choice ("" uses the default local model, `ai.localModel`; that one ""
/// picks what suits the feature best of what's pulled)
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Feature {
    Assistant,
    TextActions,
    Translate,
    Digest,
    Voice,
}

/// The default local model for every feature ("" automatic)
pub const DEFAULT_KEY: &str = "ai.localModel";

impl Feature {
    pub const ALL: [Feature; 5] = [Feature::Assistant, Feature::Voice, Feature::TextActions, Feature::Translate, Feature::Digest];
    /// Its own choice (config.json)
    pub fn key(self) -> &'static str {
        match self {
            Feature::Assistant => "assistant.model",
            Feature::TextActions => "textActions.localModel",
            Feature::Translate => "translate.localModel",
            Feature::Digest => "digest.localModel",
            Feature::Voice => "voice.model",
        }
    }
    /// As Settings names it
    pub fn name(self) -> &'static str {
        match self {
            Feature::Assistant => "Assistant",
            Feature::TextActions => "Text actions",
            Feature::Translate => "Live Translate",
            Feature::Digest => "Notification digest",
            Feature::Voice => "Voice commands",
        }
    }
    /// What it uses when its own choice is "": voice asks the assistant,
    /// so it has the assistant's
    pub fn falls_back_to(self) -> Option<Feature> {
        match self {
            Feature::Voice => Some(Feature::Assistant),
            _ => None,
        }
    }
    /// It has no choice of its own: the one chosen model (`ai.model`)
    pub fn follows_the_one_model(self) -> bool {
        matches!(self, Feature::Assistant | Feature::Voice)
    }
}

/// A text setting by its dotted key ("" when it isn't one)
pub fn setting(cfg: &Value, dotted: &str) -> String {
    let mut v = cfg;
    for k in dotted.split('.') {
        v = &v[k];
    }
    v.as_str().unwrap_or("").trim().to_string()
}

/// The model a feature asks for first: its own choice, else (voice) the
/// assistant's, else the default local model; "" when none is chosen (then
/// `pick` chooses what suits it best)
pub fn preferred(cfg: &Value, f: Feature) -> String {
    // (28 Nov, one model system: the assistant and voice use the one chosen
    // model, `ai.model` (registry.rs); their own keys were moved into it)
    if f.follows_the_one_model() {
        return super::registry::local_pref(cfg);
    }
    let own = setting(cfg, f.key());
    if !own.is_empty() {
        return own;
    }
    if let Some(up) = f.falls_back_to() {
        return preferred(cfg, up);
    }
    super::registry::local_pref(cfg)
}

/// "llama3.2" and "llama3.2:latest" are the same pulled model
pub fn same_tag(a: &str, b: &str) -> bool {
    let t = |s: &str| if s.contains(':') { s.to_string() } else { format!("{s}:latest") };
    t(a.trim()) == t(b.trim())
}

/// Families that translate well, best first (Live Translate's pick)
pub const TRANSLATE_FAMILIES: &[&str] = &["translategemma", "aya", "qwen", "gemma", "llama", "mistral"];

/// The pulled model to use: the first of `wanted` that's pulled (a choice,
/// a default; "" skipped), else the first that can answer whose name starts
/// with one of `families` (in their order), else the first that can answer
pub fn pick(pulled: &[String], wanted: &[&str], families: &[&str]) -> Option<String> {
    for w in wanted.iter().map(|w| w.trim()).filter(|w| !w.is_empty()) {
        if let Some(n) = pulled.iter().find(|n| same_tag(n, w)) {
            return Some(n.clone());
        }
    }
    let ok: Vec<&String> = pulled.iter().filter(|n| usable(n)).collect();
    for fam in families {
        if let Some(n) = ok.iter().find(|n| n.to_lowercase().starts_with(fam)) {
            return Some((*n).clone());
        }
    }
    ok.first().map(|n| (*n).clone())
}

/// "llama3.2:latest" → "Llama3.2", "qwen2.5:7b" → "Qwen2.5 7b" (a pulled
/// model has no name of its own)
pub fn pretty(id: &str) -> String {
    let s = id.strip_suffix(":latest").unwrap_or(id).replace(':', " ");
    let mut c = s.chars();
    c.next().map(|f| f.to_uppercase().collect::<String>() + c.as_str()).unwrap_or_default()
}

/// A pulled model as a model record (Ollama at `ai.ollamaUrl`, no key)
pub fn as_model(name: &str) -> Model {
    models::normalize(&json!({"provider": "ollama", "id": name, "name": pretty(name), "auth": "none"}))
}

/// One of the person's models runs on this computer: Ollama here (its own
/// endpoint, else `ollama_url`; "" the default), or an OpenAI-compatible
/// endpoint on localhost
pub fn runs_here(m: &Model, ollama_url: &str) -> bool {
    let url = if ollama_url.trim().is_empty() { "http://localhost:11434" } else { ollama_url };
    match m.provider.as_str() {
        "ollama" => is_local(if m.endpoint.is_empty() { url } else { &m.endpoint }),
        "custom" => models::is_local(&m.endpoint),
        _ => false,
    }
}

// ── What to download ───────────────────────────────────────────────────

/// A model offered for download
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Offer {
    pub name: &'static str,
    pub label: &'static str,
    /// its download (and disk) size
    pub gb: f32,
    /// the memory a computer wants for it to run well
    pub ram_gb: f32,
    /// it can use tools (the assistant)
    pub tools: bool,
    /// it sees images (a look at the screen: one model for everything when it also uses tools)
    pub vision: bool,
    pub good_for: &'static str,
}

/// Good small models, smallest first (the sizes are Ollama's downloads, 28 Nov)
pub const CATALOG: &[Offer] = &[
    Offer { name: "llama3.2:1b", label: "Llama 3.2 1B", gb: 1.3, ram_gb: 4.0, tools: true, vision: false, good_for: "The smallest: quick on older computers, for simple requests" },
    Offer { name: "gemma2:2b", label: "Gemma 2 2B", gb: 1.6, ram_gb: 6.0, tools: false, vision: false, good_for: "Writing and translation, fast" },
    Offer { name: "qwen2.5:3b", label: "Qwen 2.5 3B", gb: 1.9, ram_gb: 8.0, tools: true, vision: false, good_for: "Quick, and good with tools (the default before Qwen3)" },
    Offer { name: "llama3.2:3b", label: "Llama 3.2 3B", gb: 2.0, ram_gb: 8.0, tools: true, vision: false, good_for: "Summaries, rewriting and text actions" },
    Offer { name: "phi3.5", label: "Phi 3.5 Mini", gb: 2.2, ram_gb: 8.0, tools: false, vision: false, good_for: "Reasoning and English text" },
    Offer { name: "qwen3:4b-instruct", label: "Qwen3 4B Instruct", gb: 2.5, ram_gb: 8.0, tools: true, vision: false, good_for: "Good with tools and quick, for 8 GB computers; no screen" },
    Offer { name: "qwen3:4b", label: "Qwen3 4B Thinking", gb: 2.5, ram_gb: 8.0, tools: true, vision: false, good_for: "Thinks before it answers: better reasoning, much slower" },
    Offer { name: "phi4-mini", label: "Phi-4 Mini", gb: 2.5, ram_gb: 8.0, tools: true, vision: false, good_for: "Reasoning and English text, with tools" },
    Offer { name: "ministral-3:3b", label: "Ministral 3 3B", gb: 3.0, ram_gb: 8.0, tools: true, vision: true, good_for: "One model for everything: chat, tools and the screen (Mistral, Dec 2025)" },
    Offer { name: "qwen2.5vl:3b", label: "Qwen 2.5 VL 3B", gb: 3.2, ram_gb: 8.0, tools: false, vision: true, good_for: "Sees the screen (vision), for “What's on my screen?”" },
    Offer { name: "qwen3.5:4b", label: "Qwen3.5 4B", gb: 3.3, ram_gb: 8.0, tools: true, vision: true, good_for: "Every tool call right and sharp eyes, but slow here: it reads its whole prompt again each turn" },
    Offer { name: "qwen3-vl:4b-instruct", label: "Qwen3-VL 4B Instruct", gb: 3.3, ram_gb: 8.0, tools: true, vision: true, good_for: "One model for everything: chat, tools and the screen" },
    Offer { name: "gemma3:4b", label: "Gemma 3 4B", gb: 3.3, ram_gb: 8.0, tools: false, vision: true, good_for: "Sees the screen (vision) and writes well; no tools" },
    Offer { name: DEFAULT_MODEL, label: DEFAULT_MODEL_LABEL, gb: DEFAULT_MODEL_GB, ram_gb: 10.0, tools: true, vision: true, good_for: "The assistant's default: one model for chat, tools and the screen, the fastest and most reliable" },
    Offer { name: "qwen2.5:7b", label: "Qwen 2.5 7B", gb: 4.7, ram_gb: 16.0, tools: true, vision: false, good_for: "Better answers and tools, with the memory for it" },
];

/// How a model sits in this computer's memory
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fit {
    Good,
    /// it runs, slowly, or with little left for apps
    Tight,
    TooBig,
}

/// How `o` fits in `ram_bytes` of memory (0: not known, nothing held back)
pub fn fit(o: &Offer, ram_bytes: u64) -> Fit {
    let ram = ram_bytes as f64 / 1e9;
    if ram_bytes == 0 || ram >= o.ram_gb as f64 * 0.95 {
        // (a "16 GB" computer reports a little under 16e9 bytes)
        Fit::Good
    } else if ram >= o.gb as f64 * 1.5 + 2.0 {
        Fit::Tight
    } else {
        Fit::TooBig
    }
}

/// The model to suggest for this computer: the best one with tools that fits
pub fn suggest(ram_bytes: u64) -> &'static Offer {
    const ORDER: [&str; 3] = [DEFAULT_MODEL, "qwen3:4b-instruct", "llama3.2:1b"];
    let by = |n: &str| CATALOG.iter().find(|o| o.name == n).unwrap_or(&CATALOG[0]);
    ORDER.iter().map(|n| by(n)).find(|o| fit(o, ram_bytes) == Fit::Good).unwrap_or_else(|| by("llama3.2:1b"))
}

/// Room for a download of `need` bytes, with 1 GB to spare (0 free: not known)
pub fn disk_ok(free: u64, need: u64) -> bool {
    free == 0 || free >= need.saturating_add(1_000_000_000)
}

/// /proc/meminfo's MemTotal in bytes (0: not said)
pub fn parse_meminfo(text: &str) -> u64 {
    text.lines().find_map(|l| l.strip_prefix("MemTotal:")).and_then(|r| r.split_whitespace().next()?.parse::<u64>().ok()).map_or(0, |kb| kb * 1024)
}

/// This computer's memory in bytes (0: not known)
pub fn ram_bytes() -> u64 {
    std::fs::read_to_string("/proc/meminfo").map(|t| parse_meminfo(&t)).unwrap_or(0)
}

/// Where downloads go: $OLLAMA_MODELS, else ~/.ollama/models (Ollama run as
/// you), else the system service's /var/lib/ollama
pub fn models_dir() -> std::path::PathBuf {
    if let Some(d) = std::env::var_os("OLLAMA_MODELS").filter(|d| !d.is_empty()) {
        return d.into();
    }
    let mine = std::path::PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join(".ollama");
    if !mine.exists() && std::path::Path::new("/var/lib/ollama").exists() {
        return "/var/lib/ollama".into();
    }
    mine.join("models")
}

/// Free space on the disk a folder is on (its nearest folder that's there); 0 not known
pub fn free_bytes(dir: &std::path::Path) -> u64 {
    let mut d = dir.to_path_buf();
    while !d.exists() {
        if !d.pop() {
            return 0;
        }
    }
    let Ok(c) = std::ffi::CString::new(d.as_os_str().as_encoded_bytes()) else { return 0 };
    let mut s: libc::statvfs = unsafe { std::mem::zeroed() };
    if unsafe { libc::statvfs(c.as_ptr(), &mut s) } != 0 {
        return 0;
    }
    (s.f_bavail as u64).saturating_mul(s.f_frsize as u64)
}

/// Settings' picture of Ollama here: whether it runs, its version, every
/// model with what /api/show says, the memory and the free disk. Blocking
/// (a second or so): off the UI thread
pub fn inventory(base: &str) -> Value {
    let ram = ram_bytes();
    let free = free_bytes(&models_dir());
    let running = if is_local(base) { version(base) } else { None };
    let list: Vec<Value> = match &running {
        Some(_) => tags_all(base)
            .unwrap_or_default()
            .into_iter()
            .map(|m| {
                let d = show(base, &m.name).unwrap_or_default();
                json!({
                    "name": m.name, "bytes": m.bytes, "embedding": m.embedding,
                    "family": if d.family.is_empty() { m.family } else { d.family },
                    "params": if d.params.is_empty() { m.params } else { d.params },
                    "quant": if d.quant.is_empty() { m.quant } else { d.quant },
                    "tools": d.tools, "vision": d.vision, "context": d.context,
                })
            })
            .collect(),
        None => Vec::new(),
    };
    json!({"running": running.is_some(), "version": running.unwrap_or_default(), "models": list, "ram": ram, "free": free, "local": is_local(base)})
}


/// A tool the model asked for
#[derive(Clone, Debug, PartialEq)]
pub struct Call {
    pub name: String,
    pub args: Value,
}

/// One turn's answer: its text, and the tools it asked for
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Reply {
    pub content: String,
    pub calls: Vec<Call>,
}

/// A tool call's arguments: an object, or (some servers, some models) the
/// object written as a string
fn args_of(v: &Value) -> Value {
    match v {
        Value::Object(_) => v.clone(),
        Value::String(s) => serde_json::from_str::<Value>(s).ok().filter(Value::is_object).unwrap_or_else(|| json!({})),
        _ => json!({}),
    }
}

fn call_of(v: &Value) -> Option<Call> {
    let f = if v["function"].is_object() { &v["function"] } else { v };
    let name = f["name"].as_str()?.trim().to_string();
    if name.is_empty() {
        return None;
    }
    let args = if f.get("arguments").is_some() { &f["arguments"] } else { &f["parameters"] };
    Some(Call { name, args: args_of(args) })
}

/// Tool calls a small model wrote as text instead (`<tool_call>{…}</tool_call>`,
/// or the whole answer one {"name", "arguments"} object)
fn calls_in_text(text: &str) -> Vec<Call> {
    let mut out = Vec::new();
    let mut rest = text;
    while let Some(i) = rest.find("<tool_call>") {
        let after = &rest[i + "<tool_call>".len()..];
        let end = after.find("</tool_call>").unwrap_or(after.len());
        if let Some(c) = serde_json::from_str::<Value>(after[..end].trim()).ok().as_ref().and_then(call_of) {
            out.push(c);
        }
        rest = &after[end.min(after.len())..];
    }
    if out.is_empty() {
        let t = text.trim().trim_start_matches("```json").trim_start_matches("```").trim_end_matches("```").trim();
        if t.starts_with('{') {
            if let Some(c) = serde_json::from_str::<Value>(t).ok().filter(|v| v.get("arguments").is_some() || v.get("parameters").is_some()).as_ref().and_then(call_of) {
                out.push(c);
            }
        }
    }
    out
}

/// /api/chat's answer (not streamed): Err is what went wrong, said plainly
pub fn parse_chat(status: u16, body: &str) -> Result<Reply, String> {
    let v: Value = serde_json::from_str(body).unwrap_or(Value::Null);
    if let Some(e) = v["error"].as_str() {
        return Err(error_words(e));
    }
    if status != 200 {
        return Err(format!("Ollama answered {status}."));
    }
    let m = &v["message"];
    if !m.is_object() {
        return Err("Ollama's answer couldn't be read.".into());
    }
    let calls: Vec<Call> = m["tool_calls"].as_array().map(|l| l.iter().filter_map(call_of).collect()).unwrap_or_default();
    Ok(reply_of(m["content"].as_str().unwrap_or(""), calls))
}

/// Ollama's error, said plainly
fn error_words(e: &str) -> String {
    if e.contains("not found") {
        format!("The model isn't there: {e}. Choose another in Settings → AI & Sidebar → Models.")
    } else {
        e.to_string()
    }
}

/// A turn's words and tool calls as the assistant takes them: tool calls a
/// small model wrote as text are read as calls, a thinking model's thoughts
/// are left out
fn reply_of(content: &str, mut calls: Vec<Call>) -> Reply {
    let mut content = content.to_string();
    if calls.is_empty() {
        calls = calls_in_text(&content);
        if !calls.is_empty() {
            content.clear();
        }
    }
    if let Some(i) = content.find("</think>") {
        content = content[i + "</think>".len()..].to_string();
    }
    Reply { content: content.trim().to_string(), calls }
}

/// The options every chat turn and the warm-up share (another `num_ctx`
/// would make Ollama load the model again)
fn chat_options() -> Value {
    json!({"temperature": 0.2, "num_ctx": 8192})
}

/// How long a chat model stays loaded after a turn (the warm-up too)
pub const KEEP_ALIVE: &str = "30m";

/// The request: the turns so far, the tools it may ask for
pub fn chat_body(model: &str, messages: &[Value], tools: &Value) -> Value {
    let mut b = json!({
        "model": model,
        "messages": messages,
        "stream": false,
        // (kept loaded while the assistant may be asked again: a model read
        // from disk again costs 2-80 s on the laptop; then out of memory)
        "keep_alive": KEEP_ALIVE,
        // (a thinking model answers at once: its thoughts cost seconds a
        // turn on a CPU; models that don't think ignore it)
        "think": false,
        "options": chat_options(),
    });
    if tools.as_array().is_some_and(|l| !l.is_empty()) {
        b["tools"] = tools.clone();
    }
    b
}

/// The same request, its answer streamed a few words at a time
pub fn stream_body(model: &str, messages: &[Value], tools: &Value) -> Value {
    let mut b = chat_body(model, messages, tools);
    b["stream"] = json!(true);
    b
}

pub fn chat(base: &str, body: &Value) -> Result<Reply, String> {
    // (a first answer loads the model: up to a minute on a slow disk)
    let (status, text) = post(&format!("{base}/api/chat"), body, Duration::from_secs(180)).map_err(|e| format!("Couldn't reach Ollama: {e}"))?;
    parse_chat(status, &text)
}

/// A streamed answer as its lines come in (/api/chat with "stream": true:
/// one JSON object a line, the words in pieces, tool calls whole, `done`
/// last with Ollama's timings)
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ChatStream {
    pub content: String,
    pub calls: Vec<Call>,
    pub done: bool,
    pub error: String,
    /// Ollama's own timings, on the last line (ms): the prompt read, the words written, the model loaded
    pub prompt_ms: u64,
    /// the whole prompt's tokens, and how many of them were already read (Ollama's cache)
    pub prompt_tokens: u64,
    pub cached_tokens: u64,
    pub eval_ms: u64,
    pub load_ms: u64,
}

impl ChatStream {
    /// One line; true when it brought words
    pub fn line(&mut self, l: &str) -> bool {
        let l = l.trim();
        if l.is_empty() {
            return false;
        }
        let Ok(v) = serde_json::from_str::<Value>(l) else { return false };
        if let Some(e) = v["error"].as_str() {
            self.error = error_words(e);
            return false;
        }
        let m = &v["message"];
        let piece = m["content"].as_str().unwrap_or("");
        self.content.push_str(piece);
        if let Some(l) = m["tool_calls"].as_array() {
            self.calls.extend(l.iter().filter_map(call_of));
        }
        if v["done"].as_bool().unwrap_or(false) {
            self.done = true;
            let ms = |k: &str| v[k].as_u64().unwrap_or(0) / 1_000_000;
            self.prompt_ms = ms("prompt_eval_duration");
            self.eval_ms = ms("eval_duration");
            self.load_ms = ms("load_duration");
            self.prompt_tokens = v["prompt_eval_count"].as_u64().unwrap_or(0);
            self.cached_tokens = v["prompt_eval_cached_count"].as_u64().unwrap_or(0);
        }
        !piece.is_empty()
    }

    /// The words so far as they may show: none while they look like a tool
    /// call being written as text (`{…}`, `<tool_call>`), nor a thinking
    /// model's thoughts
    pub fn shown(&self) -> Option<String> {
        let t = self.content.trim_start();
        if t.is_empty() || t.starts_with('{') || t.starts_with("```") || t.starts_with("<tool_call>") || !self.calls.is_empty() {
            return None;
        }
        if t.starts_with("<think>") {
            let i = t.find("</think>")?;
            let rest = t[i + "</think>".len()..].trim_start();
            return (!rest.is_empty()).then(|| rest.to_string());
        }
        Some(t.to_string())
    }

    /// The prompt's tokens read for this turn (not cached)
    pub fn new_tokens(&self) -> u64 {
        self.prompt_tokens.saturating_sub(self.cached_tokens)
    }

    /// The whole turn, once done
    pub fn reply(&self) -> Result<Reply, String> {
        if !self.error.is_empty() {
            return Err(self.error.clone());
        }
        if !self.done {
            return Err("Ollama's answer stopped before the end.".into());
        }
        Ok(reply_of(&self.content, self.calls.clone()))
    }
}

/// One turn, streamed: `on` hears the words so far (at most every 50 ms,
/// never what looks like a tool call); it gives up as soon as `stop` says
/// so (the connection closed, so Ollama stops too). The first words may
/// take a while: the prompt is read first (on a computer without a
/// graphics card, some 15 words a second of what isn't cached yet).
pub fn chat_stream(base: &str, body: &Value, stop: &dyn Fn() -> bool, on: &mut dyn FnMut(&str)) -> Result<ChatStream, String> {
    let a: ureq::Agent = ureq::Agent::config_builder()
        .http_status_as_error(false)
        .timeout_connect(Some(Duration::from_secs(3)))
        // (the first line comes once the prompt is read; the assistant's own
        // watch gives up long before this)
        .timeout_per_read(Some(Duration::from_secs(240)))
        .build()
        .into();
    let resp = a
        .post(&format!("{base}/api/chat"))
        .header("Content-Type", "application/json")
        .send(serde_json::to_vec(body).unwrap_or_default())
        .map_err(|e| format!("Couldn't reach Ollama: {e}"))?;
    let status = resp.status().as_u16();
    let reader = resp.into_body().into_reader();
    if status != 200 {
        let text = read_body(reader, 64 << 10);
        return Err(parse_chat(status, &text).err().unwrap_or_else(|| format!("Ollama answered {status}.")));
    }
    let mut s = ChatStream::default();
    let mut last = Instant::now() - Duration::from_secs(1);
    for line in BufReader::new(reader).lines() {
        if stop() {
            return Err("Stopped".into());
        }
        let Ok(line) = line else { break };
        let words = s.line(&line);
        if !s.error.is_empty() {
            return Err(s.error.clone());
        }
        if words && last.elapsed() >= Duration::from_millis(50) {
            if let Some(t) = s.shown() {
                last = Instant::now();
                on(&t);
            }
        }
        if s.done {
            break;
        }
    }
    s.reply()?;
    Ok(s)
}

/// The model loaded and the conversation's start (`messages`: the system
/// prompt) read ahead, so the first question's answer starts at once
/// (Ollama keeps what it has read of a prompt and reads only the rest)
pub fn warm(base: &str, model: &str, messages: &[Value], tools: &Value) -> Result<(), String> {
    let mut msgs = messages.to_vec();
    msgs.push(json!({"role": "user", "content": "Hi"}));
    // (the same tools as every turn: they're part of the start that's read)
    let mut b = chat_body(model, &msgs, tools);
    b["options"]["num_predict"] = json!(1);
    let (status, text) = post(&format!("{base}/api/chat"), &b, Duration::from_secs(240)).map_err(|e| format!("Couldn't reach Ollama: {e}"))?;
    parse_chat(status, &text).map(|_| ())
}

/// A download's progress over its layers (/api/pull's lines)
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Pull {
    /// (digest, total, completed)
    layers: Vec<(String, u64, u64)>,
    pub status: String,
    pub done: bool,
    pub error: String,
}

impl Pull {
    /// One line of the stream
    pub fn line(&mut self, l: &str) {
        let Ok(v) = serde_json::from_str::<Value>(l.trim()) else { return };
        if let Some(e) = v["error"].as_str() {
            self.error = e.to_string();
            return;
        }
        let status = v["status"].as_str().unwrap_or("");
        if status == "success" {
            self.done = true;
        }
        self.status = status.to_string();
        if let (Some(d), Some(total)) = (v["digest"].as_str(), v["total"].as_u64()) {
            let completed = v["completed"].as_u64().unwrap_or(0).min(total);
            match self.layers.iter_mut().find(|x| x.0 == d) {
                Some(x) => {
                    x.1 = total;
                    x.2 = x.2.max(completed);
                }
                None => self.layers.push((d.to_string(), total, completed)),
            }
        }
    }
    pub fn total(&self) -> u64 {
        self.layers.iter().map(|x| x.1).sum()
    }
    pub fn completed(&self) -> u64 {
        self.layers.iter().map(|x| x.2).sum()
    }
    /// 0..1 (1 once it's done; 0 before a size is known)
    pub fn fraction(&self) -> f32 {
        if self.done {
            return 1.0;
        }
        let t = self.total();
        if t == 0 {
            0.0
        } else {
            (self.completed() as f64 / t as f64).clamp(0.0, 0.999) as f32
        }
    }
    /// What it's doing, in words
    pub fn words(&self) -> String {
        if !self.error.is_empty() {
            return self.error.clone();
        }
        if self.done {
            return "Downloaded".into();
        }
        let gb = |b: u64| b as f64 / 1e9;
        match self.status.as_str() {
            s if s.starts_with("pulling") && self.total() > 0 => format!("{:.1} of {:.1} GB", gb(self.completed()), gb(self.total())),
            s if s.starts_with("verifying") => "Checking the download…".into(),
            s if s.starts_with("writing") => "Almost done…".into(),
            _ => "Starting the download…".into(),
        }
    }
}

/// Download `model`: `on` hears the progress (at most every 250 ms, and at
/// the end); it stops when `stop` says so. Err: why it didn't finish
pub fn pull(base: &str, model: &str, stop: &dyn Fn() -> bool, on: &mut dyn FnMut(&Pull)) -> Result<(), String> {
    let a: ureq::Agent = ureq::Agent::config_builder().http_status_as_error(false).timeout_connect(Some(Duration::from_secs(5))).timeout_per_read(Some(Duration::from_secs(120))).build().into();
    let resp = a
        .post(&format!("{base}/api/pull"))
        .header("Content-Type", "application/json")
        .send(serde_json::to_vec(&json!({"model": model, "stream": true})).unwrap_or_default())
        .map_err(|e| format!("Couldn't reach Ollama: {e}"))?;
    let status = resp.status().as_u16();
    let reader = resp.into_body().into_reader();
    if status != 200 {
        let body = read_body(reader, 64 << 10);
        let mut p = Pull::default();
        p.line(&body);
        return Err(if p.error.is_empty() { format!("Ollama answered {status}.") } else { p.error });
    }
    let mut p = Pull::default();
    let mut last = std::time::Instant::now() - Duration::from_secs(1);
    for line in BufReader::new(reader).lines() {
        if stop() {
            return Err("Stopped".into());
        }
        let Ok(line) = line else { break };
        p.line(&line);
        if !p.error.is_empty() {
            on(&p);
            return Err(p.error.clone());
        }
        if p.done || last.elapsed() >= Duration::from_millis(250) {
            last = std::time::Instant::now();
            on(&p);
        }
        if p.done {
            return Ok(());
        }
    }
    if p.done {
        Ok(())
    } else {
        Err("The download stopped before the end.".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_this_computer_is_local() {
        assert!(is_local("http://localhost:11434"));
        assert!(is_local("http://127.0.0.1:11434/"));
        assert!(is_local("http://[::1]:11434"));
        assert!(!is_local("http://192.168.1.5:11434"));
        assert!(!is_local("https://ollama.example.com"));
        assert!(!is_local("http://localhost.evil.com:11434"));
        assert_eq!(base(&json!({})), "http://localhost:11434");
        assert_eq!(base(&json!({"ai": {"ollamaUrl": "http://127.0.0.1:9/ "}})), "http://127.0.0.1:9");
        assert_eq!(base(&json!({"ai": {"ollamaUrl": ""}})), "http://localhost:11434");
        assert!(is_local("127.0.0.1:11434"));
    }

    #[test]
    fn every_model_listed_with_its_details() {
        let body = r#"{"models":[{"name":"qwen2.5:3b","size":1929912432,"details":{"family":"qwen2","parameter_size":"3.1B","quantization_level":"Q4_K_M"}},{"name":"nomic-embed-text:latest","size":274302450,"details":{"family":"nomic-bert"}},{"model":"bge-m3"}]}"#;
        let all = parse_tags_all(body);
        assert_eq!(all.iter().map(|m| (m.name.as_str(), m.embedding)).collect::<Vec<_>>(), [("bge-m3", true), ("nomic-embed-text:latest", true), ("qwen2.5:3b", false)]);
        assert_eq!((all[2].family.as_str(), all[2].quant.as_str(), all[2].bytes), ("qwen2", "Q4_K_M", 1929912432));
        assert_eq!(parse_tags(body).len(), 1);
        // (as translate's, the digest's and text actions' readers did: "model" when there's no "name")
        let names: Vec<String> = parse_tags_all(r#"{"models":[{"name":"qwen2.5:7b"},{"model":"aya:8b"}]}"#).into_iter().map(|m| m.name).collect();
        assert_eq!(names, ["aya:8b", "qwen2.5:7b"]);
        assert!(parse_tags_all("not json").is_empty());
        // (only ever this computer)
        assert!(pulled("https://ollama.example.com").is_none());
        assert!(pulled("http://example.com:11434").is_none());
    }

    #[test]
    fn a_models_details_from_show() {
        let d = parse_show(r#"{"details":{"family":"llama","parameter_size":"3.2B","quantization_level":"Q4_K_M"},"capabilities":["completion","tools"],"model_info":{"general.architecture":"llama","llama.context_length":131072}}"#);
        assert_eq!(d, Details { family: "llama".into(), params: "3.2B".into(), quant: "Q4_K_M".into(), tools: Some(true), vision: false, context: 131072 });
        let v = parse_show(r#"{"details":{"family":"gemma3"},"capabilities":["completion","vision"]}"#);
        assert_eq!((v.tools, v.vision), (Some(false), true));
        // (an older server lists no capabilities: the template says)
        assert_eq!(parse_show(r#"{"template":"{{ if .Tools }}x{{ end }}"}"#).tools, Some(true));
        assert_eq!(parse_show(r#"{"template":"{{ .Prompt }}"}"#).tools, Some(false));
        assert_eq!(parse_show("{}").tools, None);
        assert_eq!(parse_show("nope"), Details::default());
    }

    #[test]
    fn deleting_says_what_happened() {
        assert_eq!(parse_delete(200, ""), Ok(()));
        assert_eq!(parse_delete(404, r#"{"error":"model 'x' not found"}"#), Err("That model isn't there any more.".into()));
        assert_eq!(parse_delete(500, r#"{"error":"disk is read-only"}"#), Err("disk is read-only".into()));
        assert_eq!(parse_delete(500, ""), Err("Ollama answered 500.".into()));
        // (never sent: not a name, or not this computer)
        assert!(delete("http://localhost:11434", "-rf").is_err());
        assert!(delete("https://ollama.example.com", "qwen2.5:3b").unwrap_err().contains("isn't on this computer"));
    }

    #[test]
    fn model_names_checked() {
        assert!(name_ok("qwen2.5:3b"));
        assert!(name_ok("library/llama3.2:latest"));
        assert!(name_ok("hf.co/bartowski/Llama-3.2-1B-Instruct-GGUF:Q4_K_M"));
        assert!(!name_ok("-rf"));
        assert!(!name_ok("../x"));
        assert!(!name_ok("a b"));
        assert!(!name_ok("x;rm"));
        assert!(!name_ok(""));
    }

    #[test]
    fn each_feature_its_model_then_the_default() {
        // (28 Nov: the assistant and voice follow the one chosen model, `ai.model`)
        let cfg = json!({"ai": {"localModel": "llama3.2:3b", "model": "local:qwen2.5:3b"}, "assistant": {"model": "gemma2:2b"}, "digest": {"localModel": " "}});
        assert_eq!(preferred(&cfg, Feature::Assistant), "qwen2.5:3b");
        assert_eq!(preferred(&cfg, Feature::Voice), "qwen2.5:3b");
        // ("" or blank: the one chosen model too)
        assert_eq!(preferred(&cfg, Feature::Digest), "qwen2.5:3b");
        assert_eq!(preferred(&cfg, Feature::TextActions), "qwen2.5:3b");
        let mut own = cfg.clone();
        own["textActions"] = json!({"localModel": "aya:8b"});
        assert_eq!(preferred(&own, Feature::TextActions), "aya:8b");
        // (no local model chosen: the old default local model, from before the move)
        assert_eq!(preferred(&json!({"ai": {"localModel": "llama3.2:3b"}}), Feature::Translate), "llama3.2:3b");
        // (nothing chosen anywhere: "", each picks for itself)
        assert_eq!(preferred(&json!({}), Feature::Digest), "");
        assert_eq!(preferred(&json!({"ai": {"localModel": "x"}}), Feature::Voice), "x");
        // (every feature its own key)
        let keys: std::collections::HashSet<&str> = Feature::ALL.iter().map(|f| f.key()).collect();
        assert_eq!(keys.len(), Feature::ALL.len());
        assert!(!keys.contains(DEFAULT_KEY));
        assert_eq!(setting(&json!({"a": {"b": 3}}), "a.b"), "");
    }

    #[test]
    fn the_pulled_model_to_use() {
        let p: Vec<String> = ["nomic-embed-text:latest", "llama3.2:latest", "qwen2.5:7b"].iter().map(|s| s.to_string()).collect();
        // what's wanted, when it's there (":latest" or not)
        assert_eq!(pick(&p, &["qwen2.5:7b"], &[]), Some("qwen2.5:7b".into()));
        assert_eq!(pick(&p, &["llama3.2"], &[]), Some("llama3.2:latest".into()));
        // the first of several wanted that's there; "" skipped
        assert_eq!(pick(&p, &["", "mistral", "qwen2.5:7b"], &[]), Some("qwen2.5:7b".into()));
        // none there: the first that can answer (not the embedding model)
        assert_eq!(pick(&p, &["missing"], &[]), Some("llama3.2:latest".into()));
        // translate's families first
        let t: Vec<String> = ["phi3", "mistral:7b", "aya-expanse:8b"].iter().map(|s| s.to_string()).collect();
        assert_eq!(pick(&t, &[], TRANSLATE_FAMILIES), Some("aya-expanse:8b".into()));
        assert_eq!(pick(&["phi3".to_string()], &[], TRANSLATE_FAMILIES), Some("phi3".into()));
        assert_eq!(pick(&["bge-m3".to_string(), "nomic-embed-text".to_string()], &[], TRANSLATE_FAMILIES), None);
        assert_eq!(pick(&[], &["x"], &[]), None);
        assert!(same_tag("llama3.2:latest", "llama3.2") && !same_tag("llama3.2:1b", "llama3.2"));
    }

    #[test]
    fn pulled_models_as_records_and_where_models_run() {
        let o = as_model("mistral:latest");
        assert_eq!((o.provider.as_str(), o.id.as_str(), o.name.as_str(), o.auth.as_str(), o.endpoint.as_str()), ("ollama", "mistral:latest", "Mistral", "none", ""));
        assert!(models::validate(&o).is_empty());
        assert_eq!(pretty("qwen2.5:7b"), "Qwen2.5 7b");
        assert_eq!(pretty("llama3.2:latest"), "Llama3.2");
        let m = |raw: Value| models::normalize(&raw);
        assert!(runs_here(&o, "http://localhost:11434"));
        assert!(runs_here(&o, ""));
        // (Ollama somewhere else isn't this computer)
        assert!(!runs_here(&o, "http://10.0.0.2:11434"));
        assert!(!runs_here(&m(json!({"provider": "ollama", "id": "x", "endpoint": "https://gpu.example.com"})), ""));
        assert!(runs_here(&m(json!({"provider": "custom", "id": "x", "endpoint": "http://127.0.0.1:8080/v1", "auth": "none"})), ""));
        assert!(!runs_here(&m(json!({"provider": "custom", "id": "x", "endpoint": "http://192.168.1.5:8080/v1", "auth": "none"})), ""));
        assert!(!runs_here(&m(json!({"provider": "anthropic", "id": "claude-x"})), ""));
    }

    #[test]
    fn the_catalogue_fits_the_memory() {
        let gb = |g: f64| (g * 1e9) as u64;
        let q7 = CATALOG.iter().find(|o| o.name == "qwen2.5:7b").unwrap();
        let q3 = CATALOG.iter().find(|o| o.name == "qwen3:4b-instruct").unwrap();
        let def = CATALOG.iter().find(|o| o.name == DEFAULT_MODEL).unwrap();
        // (a 16 GB laptop reports a little under 16e9 bytes)
        assert_eq!(fit(q7, 15_600_000_000), Fit::Good);
        assert_eq!(fit(q7, gb(12.0)), Fit::Tight);
        assert_eq!(fit(q7, gb(8.0)), Fit::TooBig);
        assert_eq!(fit(q3, gb(8.0)), Fit::Good);
        assert_eq!(fit(q3, gb(6.0)), Fit::Tight);
        assert_eq!(fit(q3, gb(4.0)), Fit::TooBig);
        assert_eq!(fit(def, 15_600_000_000), Fit::Good);
        assert_eq!(fit(def, gb(8.0)), Fit::TooBig);
        assert_eq!(fit(q7, 0), Fit::Good);
        // (the one model for everything where it fits; Qwen3 4B on 8 GB)
        assert_eq!(suggest(gb(32.0)).name, DEFAULT_MODEL);
        assert_eq!(suggest(15_600_000_000).name, DEFAULT_MODEL);
        assert_eq!(suggest(gb(8.0)).name, "qwen3:4b-instruct");
        assert!(def.tools && def.vision);
        assert_eq!(suggest(gb(4.0)).name, "llama3.2:1b");
        assert_eq!(suggest(gb(2.0)).name, "llama3.2:1b");
        // (each has words and a name Ollama takes; the default is there)
        assert!(CATALOG.iter().all(|o| name_ok(o.name) && !o.good_for.is_empty() && o.gb > 0.0 && o.ram_gb > o.gb));
        // (one model for everything: some see and use tools)
        assert!(CATALOG.iter().any(|o| o.vision && o.tools));
        assert!(CATALOG.iter().any(|o| o.name == "gemma3:4b" && o.vision && !o.tools));
        assert!(CATALOG.iter().any(|o| o.name == DEFAULT_MODEL && o.tools));
        assert!(disk_ok(gb(10.0), gb(4.7)));
        assert!(!disk_ok(gb(5.0), gb(4.7)));
        assert!(disk_ok(0, gb(4.7)));
        assert_eq!(parse_meminfo("MemTotal:       16303364 kB\nMemFree: 1 kB\n"), 16303364 * 1024);
        assert_eq!(parse_meminfo("nothing"), 0);
    }

    #[test]
    fn tool_calls_are_read() {
        let body = r#"{"model":"qwen2.5:3b","message":{"role":"assistant","content":"","tool_calls":[{"function":{"name":"set_timer","arguments":{"minutes":10}}},{"function":{"name":"get_weather","arguments":"{\"x\":1}"}}]},"done":true}"#;
        let r = parse_chat(200, body).unwrap();
        assert_eq!(r.calls.len(), 2);
        assert_eq!(r.calls[0], Call { name: "set_timer".into(), args: json!({"minutes": 10}) });
        // (arguments written as a string)
        assert_eq!(r.calls[1].args, json!({"x": 1}));
        assert_eq!(r.content, "");
    }

    #[test]
    fn plain_answers_and_errors() {
        let r = parse_chat(200, r#"{"message":{"role":"assistant","content":" It's 21 °C. "},"done":true}"#).unwrap();
        assert_eq!(r, Reply { content: "It's 21 °C.".into(), calls: vec![] });
        assert!(parse_chat(404, r#"{"error":"model 'x' not found"}"#).unwrap_err().contains("AI & Sidebar → Models"));
        assert_eq!(parse_chat(500, "oops").unwrap_err(), "Ollama answered 500.");
        assert!(parse_chat(200, "{}").is_err());
        // (a thinking model's thoughts are not the answer)
        assert_eq!(parse_chat(200, r#"{"message":{"content":"<think>hmm</think>Yes."}}"#).unwrap().content, "Yes.");
    }

    #[test]
    fn tool_calls_written_as_text() {
        let r = parse_chat(200, r#"{"message":{"content":"<tool_call>\n{\"name\": \"open_app\", \"arguments\": {\"name\": \"Firefox\"}}\n</tool_call>"}}"#).unwrap();
        assert_eq!(r.calls, vec![Call { name: "open_app".into(), args: json!({"name": "Firefox"}) }]);
        assert_eq!(r.content, "");
        let r = parse_chat(200, r#"{"message":{"content":"{\"name\": \"get_weather\", \"arguments\": {}}"}}"#).unwrap();
        assert_eq!(r.calls[0].name, "get_weather");
        // (an answer that only looks like JSON stays an answer)
        let r = parse_chat(200, r#"{"message":{"content":"{\"temp\": 3}"}}"#).unwrap();
        assert!(r.calls.is_empty() && r.content == "{\"temp\": 3}");
    }

    #[test]
    fn models_listed() {
        let l = parse_tags(r#"{"models":[{"name":"qwen2.5:3b","size":1929912432,"details":{"family":"qwen2","parameter_size":"3.1B"}},{"name":"nomic-embed-text:latest","details":{"family":"nomic-bert"}},{"name":"llama3.2:latest","size":2019393189,"details":{"parameter_size":"3.2B"}}]}"#);
        assert_eq!(l.iter().map(|m| m.name.as_str()).collect::<Vec<_>>(), ["llama3.2:latest", "qwen2.5:3b"]);
        assert_eq!(l[1].params, "3.1B");
        assert!(parse_tags("nope").is_empty());
    }

    #[test]
    fn pull_progress_over_layers() {
        let mut p = Pull::default();
        p.line(r#"{"status":"pulling manifest"}"#);
        assert_eq!(p.fraction(), 0.0);
        assert_eq!(p.words(), "Starting the download…");
        p.line(r#"{"status":"pulling aaa","digest":"sha256:aaa","total":1000,"completed":250}"#);
        p.line(r#"{"status":"pulling bbb","digest":"sha256:bbb","total":1000}"#);
        assert!((p.fraction() - 0.125).abs() < 1e-3);
        // (a layer never goes back)
        p.line(r#"{"status":"pulling aaa","digest":"sha256:aaa","total":1000,"completed":100}"#);
        p.line(r#"{"status":"pulling bbb","digest":"sha256:bbb","total":1000,"completed":1000}"#);
        assert!((p.fraction() - 0.625).abs() < 1e-3);
        assert!(p.words().contains("of 0.0 GB") || p.words().contains("GB"));
        p.line(r#"{"status":"verifying sha256 digest"}"#);
        assert_eq!(p.words(), "Checking the download…");
        assert!(p.fraction() < 1.0);
        p.line(r#"{"status":"success"}"#);
        assert!(p.done && p.fraction() == 1.0);
        let mut e = Pull::default();
        e.line(r#"{"error":"pull model manifest: file does not exist"}"#);
        assert!(e.error.contains("does not exist") && !e.done);
        e.line("not json");
        assert_eq!(e.words(), e.error);
    }

    #[test]
    fn a_request_has_its_tools() {
        let b = chat_body("m", &[json!({"role": "user", "content": "hi"})], &json!([{"type": "function"}]));
        assert_eq!(b["stream"], json!(false));
        assert_eq!(b["tools"].as_array().unwrap().len(), 1);
        assert!(chat_body("m", &[], &json!([])).get("tools").is_none());
        let s = stream_body("m", &[], &json!([]));
        assert_eq!(s["stream"], json!(true));
        // (the same options as every turn: another num_ctx loads the model again)
        assert_eq!(s["options"], b["options"]);
        // (no thinking, and kept loaded while the assistant may be asked again)
        assert_eq!(b["think"], json!(false));
        assert_eq!(b["keep_alive"], json!(KEEP_ALIVE));
    }

    #[test]
    fn the_new_prompt_tokens_are_the_ones_not_cached() {
        // (Ollama 0.40: prompt_eval_count is the whole prompt; the cached part is said apart)
        let mut k = ChatStream::default();
        k.line(r#"{"message":{"content":"Hi"},"done":true,"prompt_eval_count":1250,"prompt_eval_cached_count":1212,"prompt_eval_duration":900000000}"#);
        assert_eq!((k.prompt_tokens, k.cached_tokens, k.new_tokens(), k.prompt_ms), (1250, 1212, 38, 900));
        let mut old = ChatStream::default();
        old.line(r#"{"message":{"content":"Hi"},"done":true,"prompt_eval_count":40}"#);
        assert_eq!(old.new_tokens(), 40);
    }

    #[test]
    fn a_streamed_answer_line_by_line() {
        let mut s = ChatStream::default();
        assert!(s.line(r#"{"message":{"role":"assistant","content":"Hel"},"done":false}"#));
        assert_eq!(s.shown().as_deref(), Some("Hel"));
        assert!(s.line(r#"{"message":{"role":"assistant","content":"lo!"},"done":false}"#));
        assert!(!s.line(""));
        assert!(!s.line("not json"));
        assert!(s.reply().is_err(), "not done yet");
        s.line(r#"{"message":{"role":"assistant","content":""},"done":true,"prompt_eval_count":20,"prompt_eval_duration":250000000,"eval_duration":900000000,"load_duration":3000000}"#);
        assert!(s.done);
        assert_eq!((s.prompt_tokens, s.prompt_ms, s.eval_ms, s.load_ms), (20, 250, 900, 3));
        assert_eq!(s.reply().unwrap(), Reply { content: "Hello!".into(), calls: vec![] });
        // (tool calls come whole, and nothing of them shows as words)
        let mut t = ChatStream::default();
        t.line(r#"{"message":{"content":"","tool_calls":[{"function":{"name":"timer_start","arguments":{"seconds":600}}}]},"done":false}"#);
        t.line(r#"{"message":{"content":""},"done":true}"#);
        assert_eq!(t.shown(), None);
        assert_eq!(t.reply().unwrap().calls[0].name, "timer_start");
        // (a call written as text never shows, and is read as a call at the end)
        let mut x = ChatStream::default();
        x.line(r#"{"message":{"content":"{\"name\": \"weather_get\", "}}"#);
        assert_eq!(x.shown(), None);
        x.line(r#"{"message":{"content":"\"arguments\": {}}"},"done":true}"#);
        assert_eq!(x.reply().unwrap().calls[0].name, "weather_get");
        // (an error line)
        let mut e = ChatStream::default();
        e.line(r#"{"error":"model 'x' not found"}"#);
        assert!(e.reply().unwrap_err().contains("Models"));
        // (a thinking model: its thoughts never show)
        let mut k = ChatStream::default();
        k.line(r#"{"message":{"content":"<think>hmm"}}"#);
        assert_eq!(k.shown(), None);
        k.line(r#"{"message":{"content":"</think> Yes."}}"#);
        assert_eq!(k.shown().as_deref(), Some("Yes."));
    }

    #[test]
    fn a_streamed_turn_over_http() {
        // (a stand-in for Ollama: three lines, a pause between them)
        use std::io::Write;
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        std::thread::spawn(move || {
            let (mut c, _) = l.accept().unwrap();
            let mut buf = [0u8; 65536];
            let _ = c.read(&mut buf);
            let _ = c.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: application/x-ndjson\r\nConnection: close\r\n\r\n");
            for l in [r#"{"message":{"content":"Hello"},"done":false}"#, r#"{"message":{"content":" there."},"done":false}"#, r#"{"message":{"content":""},"done":true}"#] {
                let _ = c.write_all(l.as_bytes());
                let _ = c.write_all(b"\n");
                let _ = c.flush();
                std::thread::sleep(Duration::from_millis(80));
            }
        });
        let mut seen = Vec::new();
        let s = chat_stream(&format!("http://127.0.0.1:{port}"), &stream_body("m", &[], &json!([])), &|| false, &mut |t| seen.push(t.to_string())).unwrap();
        assert_eq!(s.reply().unwrap().content, "Hello there.");
        // (the words came as they were written, before the end)
        assert_eq!(seen.first().map(String::as_str), Some("Hello"));
    }
}
