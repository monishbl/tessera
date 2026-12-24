//! `screen.look` (28 Nov evening): a look at the screen, only when asked.
//!
//! The screen (the display the app in front is on), or that window alone,
//! is captured by grim into memory (`capture`: its JPEG comes back on
//! grim's output, never a file), already shrunk to `MAX_SIDE` px on its
//! longest side (grim's own scale: `scale_for`; a vision model's time grows
//! with the pixels), shown to a vision model on this computer (`pick`:
//! `ai.visionModel`, else the chat model when Ollama says it can see (one
//! model for everything: no second model in memory), else the benchmark's
//! choice `DEFAULT`, else any vision model pulled), and its answer streams
//! into the card. Nothing goes to the cloud. The app in
//! front is checked first: one marked private (`ai.privateApps`, the
//! password managers) is never looked at, nor the lock screen; then every
//! window in the picture (core's on_screen, 24 Dec: one beside the front app
//! was looked at, and the words can go on to a cloud model with the
//! conversation, or into the thread).
//!
//! The card's thumbnail (EVENTS.md `assistant.image`) is a small copy in
//! $XDG_RUNTIME_DIR (memory, mode 600), removed when the card closes, at
//! New chat and at the next look.

use serde_json::{json, Value};
use std::io::Write;
use std::process::{Command, Stdio};
use tessera_core::services::ai::ollama;
use tessera_core::services::ai::on_screen::Kept;

/// Models that can see, best first (the benchmark's: models.md)
pub const FAMILIES: &[&str] = &["gemma4", "qwen3.5", "gemma3", "qwen3-vl", "ministral-3", "qwen2.5vl", "llama3.2-vision", "minicpm-v", "llava", "granite3.2-vision", "moondream", "mistral-small3"];
/// Of those, the ones that can't use tools (never the chat model unless chosen)
pub const NO_TOOLS: &[&str] = &["gemma3", "qwen2.5vl", "llama3.2-vision", "minicpm-v", "llava", "granite3.2-vision", "moondream"];
/// The vision model offered for download, and used when it's there
pub const DEFAULT: &str = "gemma4:e4b-it-qat";
/// The longest side of what the model is shown, in pixels (TESSERA_LOOK_PX
/// for trying others). models.md: 768 halved every model's look against
/// 1024 (Gemma 4 E4B 12 s, Qwen3-VL 77 s against 149 s) and read every test
/// screen right
pub const MAX_SIDE: u32 = 768;

/// The longest side to shrink to
pub fn max_side() -> u32 {
    tessera_core::env::var("LOOK_PX").and_then(|v| v.trim().parse::<u32>().ok()).filter(|n| (256..=4096).contains(n)).unwrap_or(MAX_SIDE)
}

/// grim's scale for a capture of this logical size so its longest side is
/// at most `max` px (never larger than the logical size)
pub fn scale_for(w: f64, h: f64, max: u32) -> f64 {
    let longest = w.max(h);
    if longest <= 0.0 {
        return 1.0;
    }
    (max as f64 / longest).clamp(0.05, 1.0)
}

/// The vision model to ask: the one chosen (`ai.visionModel`), the chat
/// model when Ollama says it can see (`chat_sees`: one model for
/// everything, already in memory), the default, any that can
pub fn pick(pulled: &[String], chosen: &str, chat: &str, chat_sees: bool) -> Option<String> {
    if !chosen.trim().is_empty() {
        if let Some(n) = pulled.iter().find(|n| ollama::same_tag(n, chosen)) {
            return Some(n.clone());
        }
    }
    if chat_sees && !chat.is_empty() && pulled.iter().any(|n| ollama::same_tag(n, chat)) {
        return Some(chat.to_string());
    }
    if let Some(n) = pulled.iter().find(|n| ollama::same_tag(n, DEFAULT)) {
        return Some(n.clone());
    }
    for f in FAMILIES {
        if let Some(n) = pulled.iter().find(|n| n.to_lowercase().starts_with(f)) {
            return Some(n.clone());
        }
    }
    None
}

/// Base64 (standard, padded): the picture as Ollama takes it
pub fn b64(data: &[u8]) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for c in data.chunks(3) {
        let b = [c[0], *c.get(1).unwrap_or(&0), *c.get(2).unwrap_or(&0)];
        let n = (b[0] as u32) << 16 | (b[1] as u32) << 8 | b[2] as u32;
        out.push(T[(n >> 18) as usize & 63] as char);
        out.push(T[(n >> 12) as usize & 63] as char);
        out.push(if c.len() > 1 { T[(n >> 6) as usize & 63] as char } else { '=' });
        out.push(if c.len() > 2 { T[n as usize & 63] as char } else { '=' });
    }
    out
}

/// What's in front, from Hyprland
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Front {
    /// its class, lower case
    pub class: String,
    /// its place, "x,y wxh"
    pub geo: String,
    /// its corner on its display
    pub corner: (f64, f64),
    pub window_size: (f64, f64),
    /// the display it's on, and that display's logical size
    pub output: String,
    pub output_size: (f64, f64),
}

/// A display's logical size: its pixels over its scale, turned when it's on its side
pub fn logical(w: f64, h: f64, scale: f64, transform: i64) -> (f64, f64) {
    let s = if scale > 0.0 { scale } else { 1.0 };
    let (w, h) = (w / s, h / s);
    if transform % 2 == 1 {
        (h, w)
    } else {
        (w, h)
    }
}

fn bare(mons: &Value) -> Option<Front> {
    let m = mons.as_array()?.iter().find(|m| m["focused"] == true)?;
    let f = |v: &Value| v.as_f64().unwrap_or(0.0);
    Some(Front {
        output: m["name"].as_str()?.to_string(),
        output_size: logical(f(&m["width"]), f(&m["height"]), f(&m["scale"]), m["transform"].as_i64().unwrap_or(0)),
        ..Default::default()
    })
}

pub fn front() -> Option<Front> {
    let w: Value = serde_json::from_str(&tessera_core::services::hypr::request("j/activewindow").ok()?).ok()?;
    if !w["at"].is_array() {
        // (the bare desktop, no window in use: the display in use)
        let mons: Value = serde_json::from_str(&tessera_core::services::hypr::request("j/monitors").ok()?).ok()?;
        return bare(&mons);
    }
    let class = w["class"].as_str().unwrap_or("").to_lowercase();
    let at = w["at"].as_array()?;
    let size = w["size"].as_array()?;
    let geo = format!("{},{} {}x{}", at.first()?.as_i64()?, at.get(1)?.as_i64()?, size.first()?.as_i64()?, size.get(1)?.as_i64()?);
    let mon_id = w["monitor"].as_i64().unwrap_or(-1);
    let mons: Value = serde_json::from_str(&tessera_core::services::hypr::request("j/monitors").ok()?).ok()?;
    let list = mons.as_array()?;
    let m = list.iter().find(|m| m["id"].as_i64() == Some(mon_id)).or_else(|| list.iter().find(|m| m["focused"] == true))?;
    let f = |v: &Value| v.as_f64().unwrap_or(0.0);
    Some(Front {
        class,
        geo,
        corner: (f(&at[0]) - f(&m["x"]), f(&at[1]) - f(&m["y"])),
        window_size: (f(&size[0]), f(&size[1])),
        output: m["name"].as_str().unwrap_or("").to_string(),
        output_size: logical(f(&m["width"]), f(&m["height"]), f(&m["scale"]), m["transform"].as_i64().unwrap_or(0)),
    })
}

/// Why the picture just taken isn't looked at
pub fn refusal(k: Kept) -> &'static str {
    match k {
        Kept::Private => "I can't look at the screen: an app marked private is showing.",
        Kept::Unsure => "I can't look at the screen: Tessera can't tell which apps are showing.",
    }
}

/// grim's arguments: the display or the window, shrunk by `scale` (of its
/// logical size: `scale_for`), JPEG, to its output (memory, never a file)
pub fn grim_args(window: Option<&str>, output: &str, scale: f64) -> Vec<String> {
    let mut a: Vec<String> = vec!["-t".into(), "jpeg".into(), "-q".into(), "80".into(), "-s".into(), format!("{:.3}", scale.clamp(0.05, 1.0))];
    match window {
        Some(g) => a.extend(["-g".into(), g.to_string()]),
        None if !output.is_empty() => a.extend(["-o".into(), output.to_string()]),
        None => {}
    }
    a.push("-".into());
    a
}

/// The capture, in memory (grim writes it to its output; no file)
pub fn capture(args: &[String]) -> Result<Vec<u8>, String> {
    let out = Command::new("grim").args(args).stdin(Stdio::null()).stderr(Stdio::piped()).output().map_err(|e| format!("The screen couldn't be captured (grim: {e})."))?;
    if !out.status.success() || out.stdout.len() < 100 {
        return Err(format!("The screen couldn't be captured: {}", String::from_utf8_lossy(&out.stderr).trim()));
    }
    Ok(out.stdout)
}

/// The card's thumbnail: a copy in $XDG_RUNTIME_DIR (memory), mode 600
pub fn thumbnail(jpeg: &[u8], run: u64) -> Option<String> {
    let dir = std::path::PathBuf::from(std::env::var("XDG_RUNTIME_DIR").ok()?).join("tessera-assistant");
    std::fs::create_dir_all(&dir).ok()?;
    let p = dir.join(format!("look-{}-{run}.jpg", std::process::id()));
    use std::os::unix::fs::OpenOptionsExt;
    let mut f = std::fs::OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(&p).ok()?;
    f.write_all(jpeg).ok()?;
    Some(p.to_string_lossy().into_owned())
}

/// The thumbnail gone (closed, New chat, the next look)
pub fn forget(path: &str) {
    if !path.is_empty() && path.contains("/tessera-assistant/look-") {
        let _ = std::fs::remove_file(path);
    }
}

/// The question to the vision model
pub fn messages(question: &str, window: bool, image_b64: String) -> Vec<Value> {
    let q = question.trim();
    let q = if q.is_empty() { "What's on my screen?" } else { q };
    let what = if window { "one window of the user's Linux desktop" } else { "the user's Linux desktop" };
    vec![
        json!({"role": "system", "content": format!(
            "You see a screenshot of {what}. Answer the user's question about it, briefly and specifically: one to four short sentences, plain text. \
             Quote text that matters exactly. For a general question, say which app is in front and what it shows. Don't describe the screenshot as a screenshot."
        )}),
        json!({"role": "user", "content": q, "images": [image_b64]}),
    ]
}

/// Ask `model` about the picture, streamed (`on` hears the words so far)
pub fn ask(base: &str, model: &str, question: &str, window: bool, jpeg: &[u8], stop: &dyn Fn() -> bool, on: &mut dyn FnMut(&str)) -> Result<(String, u64), String> {
    let t0 = std::time::Instant::now();
    let body = ollama::stream_body(model, &messages(question, window, b64(jpeg)), &json!([]));
    let s = ollama::chat_stream(base, &body, stop, on)?;
    let r = s.reply()?;
    Ok((r.content.trim().to_string(), t0.elapsed().as_millis() as u64))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64_as_everyone_writes_it() {
        assert_eq!(b64(b""), "");
        assert_eq!(b64(b"f"), "Zg==");
        assert_eq!(b64(b"fo"), "Zm8=");
        assert_eq!(b64(b"foo"), "Zm9v");
        assert_eq!(b64(b"foobar"), "Zm9vYmFy");
        assert_eq!(b64(&[0xff, 0xfe, 0x00]), "//4A");
    }

    #[test]
    fn the_vision_model_picked() {
        let s = |v: &[&str]| v.iter().map(|x| x.to_string()).collect::<Vec<_>>();
        let pulled = s(&["qwen3:4b-instruct", "gemma3:4b", "qwen2.5vl:3b"]);
        assert_eq!(pick(&pulled, "", "qwen3:4b-instruct", false).as_deref(), Some("gemma3:4b"));
        assert_eq!(pick(&pulled, "qwen2.5vl:3b", "qwen3:4b-instruct", false).as_deref(), Some("qwen2.5vl:3b"));
        // (one model for everything: the chat model sees, so it looks too;
        // nothing chosen for vision, no second model in memory)
        let one = s(&["qwen3-vl:4b-instruct", "gemma3:4b"]);
        assert_eq!(pick(&one, "", "qwen3-vl:4b-instruct", true).as_deref(), Some("qwen3-vl:4b-instruct"));
        assert_eq!(pick(&s(&["ministral-3:3b"]), "", "ministral-3:3b", true).as_deref(), Some("ministral-3:3b"));
        // (a vision model chosen on purpose still wins)
        assert_eq!(pick(&one, "gemma3:4b", "qwen3-vl:4b-instruct", true).as_deref(), Some("gemma3:4b"));
        assert_eq!(pick(&s(&["llava:7b", "qwen2.5:3b"]), "", "qwen2.5:3b", false).as_deref(), Some("llava:7b"));
        assert_eq!(pick(&s(&["qwen2.5:3b"]), "", "qwen2.5:3b", false), None);
    }

    #[test]
    fn captured_to_memory_only() {
        let a = grim_args(None, "eDP-1", 0.5);
        assert_eq!(a.last().map(String::as_str), Some("-"), "to grim's output, not a file");
        assert!(a.windows(2).any(|w| w == ["-o", "eDP-1"]));
        assert!(a.windows(2).any(|w| w == ["-s", "0.500"]));
        let w = grim_args(Some("10,20 800x600"), "eDP-1", 1.0);
        assert!(w.windows(2).any(|x| x == ["-g", "10,20 800x600"]));
        assert!(!w.iter().any(|x| x == "-o"));
        let m = messages("", false, "AAAA".into());
        assert_eq!(m[1]["content"], "What's on my screen?");
        assert_eq!(m[1]["images"][0], "AAAA");
        forget("/etc/passwd");
        // (shrunk before it's shown: the longest side MAX_SIDE)
        assert_eq!(scale_for(1920.0, 1200.0, 1024), 1024.0 / 1920.0);
        assert_eq!(scale_for(800.0, 600.0, 1024), 1.0, "never made bigger");
        assert_eq!(scale_for(1200.0, 1920.0, 768), 0.4);
        assert_eq!(scale_for(0.0, 0.0, 1024), 1.0);
        // (a 2880x1800 display at 1.5 is 1920x1200 logical; on its side, 1200x1920)
        assert_eq!(logical(2880.0, 1800.0, 1.5, 0), (1920.0, 1200.0));
        assert_eq!(logical(2880.0, 1800.0, 1.5, 1), (1200.0, 1920.0));
        assert_eq!(MAX_SIDE, 768);
        assert!(std::path::Path::new("/etc/passwd").exists(), "only its own thumbnails are removed");
    }
}
