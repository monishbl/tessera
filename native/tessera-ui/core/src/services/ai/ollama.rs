//! Ollama on this computer (localhost:11434, Settings → AI's `ai.ollamaUrl`),
//! for the assistant: is it there, which models it has (/api/tags), a chat
//! turn with tools (/api/chat, not streamed: the answers are short and each
//! turn may be a tool call) and a model's download (/api/pull, its progress
//! streamed a line at a time). Plain HTTP to this computer: no keys, no TLS.
//!
//! The parsing is apart from the requests (tested below): a reply's text and
//! tool calls, the tags list, the pull's progress over its layers.

use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Read};
use std::time::Duration;

/// The small model offered on first use: tool calling, about 2 GB
pub const DEFAULT_MODEL: &str = "qwen2.5:3b";
pub const DEFAULT_MODEL_LABEL: &str = "Qwen 2.5 3B Instruct";
pub const DEFAULT_MODEL_GB: f32 = 1.9;

/// The server (`ai.ollamaUrl`, Settings → AI), without a trailing slash
pub fn base(cfg: &Value) -> String {
    cfg["ai"]["ollamaUrl"].as_str().unwrap_or("http://localhost:11434").trim().trim_end_matches('/').to_string()
}

/// Only this computer: the assistant's requests never leave it this way
pub fn is_local(base: &str) -> bool {
    let rest = base.strip_prefix("http://").or_else(|| base.strip_prefix("https://")).unwrap_or(base);
    let host = rest.split(['/', '?']).next().unwrap_or("");
    let host = if host.starts_with('[') { host.split(']').next().unwrap_or("").trim_start_matches('[') } else { host.rsplit_once(':').map_or(host, |(h, _)| h) };
    matches!(host, "localhost" | "127.0.0.1" | "::1")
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
}

/// /api/tags's answer
pub fn parse_tags(body: &str) -> Vec<Local> {
    let v: Value = serde_json::from_str(body).unwrap_or(Value::Null);
    let mut out: Vec<Local> = v["models"]
        .as_array()
        .map(|l| {
            l.iter()
                .filter_map(|m| {
                    let name = m["name"].as_str().or_else(|| m["model"].as_str())?.to_string();
                    // (embedding models can't chat)
                    let fam = m["details"]["family"].as_str().unwrap_or("");
                    if name.contains("embed") || fam.contains("bert") {
                        return None;
                    }
                    Some(Local { name, bytes: m["size"].as_u64().unwrap_or(0), params: m["details"]["parameter_size"].as_str().unwrap_or("").to_string() })
                })
                .collect()
        })
        .unwrap_or_default();
    out.sort_by(|a, b| a.name.cmp(&b.name));
    out
}

pub fn tags(base: &str) -> Result<Vec<Local>, String> {
    let (status, body) = get(&format!("{base}/api/tags"), Duration::from_secs(5))?;
    if status != 200 {
        return Err(format!("Ollama answered {status}"));
    }
    Ok(parse_tags(&body))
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
        return Err(if e.contains("not found") { format!("The model isn't there: {e}. Choose another in Settings → Assistant.") } else { e.to_string() });
    }
    if status != 200 {
        return Err(format!("Ollama answered {status}."));
    }
    let m = &v["message"];
    if !m.is_object() {
        return Err("Ollama's answer couldn't be read.".into());
    }
    let mut content = m["content"].as_str().unwrap_or("").to_string();
    let mut calls: Vec<Call> = m["tool_calls"].as_array().map(|l| l.iter().filter_map(call_of).collect()).unwrap_or_default();
    if calls.is_empty() {
        calls = calls_in_text(&content);
        if !calls.is_empty() {
            content.clear();
        }
    }
    // (a thinking model's thoughts are left out of the answer)
    if let Some(i) = content.find("</think>") {
        content = content[i + "</think>".len()..].to_string();
    }
    Ok(Reply { content: content.trim().to_string(), calls })
}

/// The request: the turns so far, the tools it may ask for
pub fn chat_body(model: &str, messages: &[Value], tools: &Value) -> Value {
    let mut b = json!({
        "model": model,
        "messages": messages,
        "stream": false,
        // (kept loaded a while for a follow-up, then out of memory)
        "keep_alive": "5m",
        "options": {"temperature": 0.2, "num_ctx": 8192},
    });
    if tools.as_array().is_some_and(|l| !l.is_empty()) {
        b["tools"] = tools.clone();
    }
    b
}

pub fn chat(base: &str, body: &Value) -> Result<Reply, String> {
    // (a first answer loads the model: up to a minute on a slow disk)
    let (status, text) = post(&format!("{base}/api/chat"), body, Duration::from_secs(180)).map_err(|e| format!("Couldn't reach Ollama: {e}"))?;
    parse_chat(status, &text)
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
        assert!(parse_chat(404, r#"{"error":"model 'x' not found"}"#).unwrap_err().contains("Settings → Assistant"));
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
    }
}
