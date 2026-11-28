//! The one conversation (28 Nov, "one conversation everywhere"): the
//! sidebar's open chat is the thread every surface adds to. The sidebar,
//! Search's Ask AI, the island and centre assistant, voice, Circle to Search
//! and text actions append their turns to it, each tagged with where it was
//! asked (assist::Source). Only New chat starts another (the sidebar's
//! pencil, the assistant card's New chat: `assistant.newChat`); there is no
//! idle timeout.
//!
//! Where it lives: the sidebar's `Chat` (services/ai/mod.rs) owns the rows
//! and writes them with the chat history (chats.rs), as before. It mirrors
//! the thread here (`publish`) whenever it changes, so the assistant (the
//! host, in the same process) reads what was said (`snapshot`) without
//! asking the sidebar. A turn asked elsewhere comes to the sidebar as its
//! `append` command (`append_line`), and the sidebar adds it and saves.
//!
//! What goes to the model (`context`): bounded, for speed with small local
//! models. The last `KEEP` turns (three questions and their answers) go as
//! they were, each cut to `TURN_CHARS`; the ones before them go as one
//! short line ("Earlier in this chat, the user asked about: …") of their
//! questions' starts, at most `SUMMARY_CHARS`. No model writes the summary
//! (that would cost a turn of the model before every answer). Ollama keeps
//! what it read of the start of a request, and the start stays the same
//! while the thread grows within the window, so a follow-up reads only its
//! new turns.

use serde_json::{json, Value};
use std::sync::Mutex;

/// Turns sent as they were (3 exchanges)
pub const KEEP: usize = 6;
/// Each of those cut to this many characters
pub const TURN_CHARS: usize = 700;
/// The line for the turns before them
pub const SUMMARY_CHARS: usize = 360;

/// One turn of the thread
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Turn {
    /// user | assistant
    pub role: String,
    pub text: String,
    /// assist::Source's tag ("" the sidebar's own, from before tags)
    pub source: String,
}

impl Turn {
    pub fn new(role: &str, text: &str, source: &str) -> Turn {
        Turn { role: role.into(), text: text.into(), source: source.into() }
    }
}

#[derive(Default)]
struct Shared {
    /// the open chat's id ("" a new chat, not saved yet)
    id: String,
    turns: Vec<Turn>,
    /// counts every change (a New chat too)
    version: u64,
}

static SHARED: Mutex<Shared> = Mutex::new(Shared { id: String::new(), turns: Vec::new(), version: 0 });

/// The sidebar's chat changed: the thread as it is now
pub fn publish(id: &str, turns: Vec<Turn>) {
    let mut s = SHARED.lock().unwrap_or_else(|e| e.into_inner());
    if s.id == id && s.turns == turns {
        return;
    }
    s.id = id.to_string();
    s.turns = turns;
    s.version += 1;
}

/// The thread now: (its chat's id, its turns, its version)
pub fn snapshot() -> (String, Vec<Turn>, u64) {
    let s = SHARED.lock().unwrap_or_else(|e| e.into_inner());
    (s.id.clone(), s.turns.clone(), s.version)
}

fn cut(s: &str, most: usize) -> String {
    let t = s.trim();
    if t.chars().count() <= most {
        return t.to_string();
    }
    let mut out: String = t.chars().take(most.saturating_sub(1)).collect();
    out.push('…');
    out
}

/// The line that stands for the turns before the window ("" none)
pub fn summary(older: &[Turn]) -> String {
    let asked: Vec<String> = older.iter().filter(|t| t.role == "user" && !t.text.trim().is_empty()).map(|t| cut(&t.text.replace('\n', " "), 80)).collect();
    if asked.is_empty() {
        return String::new();
    }
    let head = "Earlier in this chat, the user asked about: ";
    let mut s = String::from(head);
    // (the latest first: they matter most to a follow-up)
    for (i, a) in asked.iter().rev().enumerate() {
        let piece = if i == 0 { a.clone() } else { format!("; {a}") };
        if s.chars().count() + piece.chars().count() > SUMMARY_CHARS {
            break;
        }
        s += &piece;
    }
    s.push('.');
    s
}

/// The thread as the model reads it before a new request: the summary line
/// (a system message, when there are turns before the window), then the last
/// `KEEP` turns as user and assistant messages. Turns with no words (a
/// stopped answer) are left out
pub fn context(turns: &[Turn]) -> Vec<Value> {
    let turns: Vec<&Turn> = turns.iter().filter(|t| (t.role == "user" || t.role == "assistant") && !t.text.trim().is_empty()).collect();
    let mut start = turns.len().saturating_sub(KEEP);
    // (the window starts with a question, not an answer on its own)
    if turns.get(start).is_some_and(|t| t.role == "assistant") {
        start += 1;
    }
    let older: Vec<Turn> = turns[..start].iter().map(|t| (*t).clone()).collect();
    let mut out = Vec::new();
    let s = summary(&older);
    if !s.is_empty() {
        out.push(json!({"role": "system", "content": s}));
    }
    for t in &turns[start..] {
        out.push(json!({"role": t.role, "content": cut(&t.text, TURN_CHARS)}));
    }
    out
}

/// The same for a cloud model (models.rs's turns: {role, text})
pub fn cloud_turns(turns: &[Turn]) -> Vec<Value> {
    let mut out = Vec::new();
    for m in context(turns) {
        let text = m["content"].as_str().unwrap_or("").to_string();
        match m["role"].as_str() {
            // (a system line: said as the user's, before the real turns)
            Some("system") => {
                out.push(json!({"role": "user", "text": text}));
                out.push(json!({"role": "assistant", "text": "Understood."}));
            }
            Some(r) => out.push(json!({"role": r, "text": text})),
            None => {}
        }
    }
    out
}

/// The sidebar's `append` command for a turn asked elsewhere: the question,
/// the answer, where it was asked, the model, its steps' labels
pub fn append_line(source: &str, question: &str, answer: &str, model: &str, steps: &[String]) -> Value {
    json!({"cmd": "append", "surface": "sidebar", "source": source, "question": question, "answer": answer, "model": model, "steps": steps})
}

#[cfg(test)]
mod tests {
    use super::*;

    fn conv(n: usize) -> Vec<Turn> {
        (0..n).map(|i| if i % 2 == 0 { Turn::new("user", &format!("question {}", i / 2), "island") } else { Turn::new("assistant", &format!("answer {}", i / 2), "island") }).collect()
    }

    #[test]
    fn a_short_thread_goes_whole() {
        let c = context(&conv(4));
        assert_eq!(c.len(), 4);
        assert_eq!(c[0], json!({"role": "user", "content": "question 0"}));
        assert_eq!(c[3]["role"], "assistant");
        assert!(context(&[]).is_empty());
    }

    #[test]
    fn a_long_thread_is_bounded() {
        let c = context(&conv(40));
        // (a summary line and the last six turns, however long it grows)
        assert_eq!(c.len(), 1 + KEEP);
        assert_eq!(c[0]["role"], "system");
        let s = c[0]["content"].as_str().unwrap();
        assert!(s.starts_with("Earlier in this chat, the user asked about: question 16; question 15"), "{s}");
        assert!(s.chars().count() <= SUMMARY_CHARS + 1);
        assert_eq!(c[1]["content"], "question 17");
        assert_eq!(c[KEEP]["content"], "answer 19");
        // (a long turn is cut)
        let mut t = conv(2);
        t[1].text = "word ".repeat(500);
        let c = context(&t);
        assert!(c[1]["content"].as_str().unwrap().chars().count() <= TURN_CHARS);
        assert!(c[1]["content"].as_str().unwrap().ends_with('…'));
        // (the whole request stays small: some 4 KB at most)
        let mut big = conv(200);
        for x in &mut big {
            x.text = "x".repeat(5000);
        }
        assert!(serde_json::to_string(&context(&big)).unwrap().len() < 5200);
    }

    #[test]
    fn the_window_starts_with_a_question_and_skips_empty_turns() {
        let mut t = conv(7);
        t.insert(3, Turn::new("assistant", "  ", "sidebar"));
        t.insert(0, Turn::new("note", "Switched to Claude.", ""));
        let c = context(&t);
        assert!(c.iter().all(|m| m["content"] != "Switched to Claude." && m["content"] != "  "));
        assert_eq!(c.iter().find(|m| m["role"] != "system").unwrap()["role"], "user");
        // (for a cloud model: the summary said as a user turn, answered)
        let ct = cloud_turns(&conv(20));
        assert_eq!(ct[0]["role"], "user");
        assert!(ct[0]["text"].as_str().unwrap().starts_with("Earlier in this chat"));
        assert_eq!(ct[1]["role"], "assistant");
        assert!(ct.iter().all(|m| m.get("text").is_some()));
    }

    #[test]
    fn the_thread_is_shared() {
        publish("abc", conv(2));
        let (id, turns, v) = snapshot();
        assert_eq!((id.as_str(), turns.len()), ("abc", 2));
        // (the same again: no change)
        publish("abc", conv(2));
        assert_eq!(snapshot().2, v);
        // (New chat: empty, a new version)
        publish("", Vec::new());
        let (id, turns, v2) = snapshot();
        assert!(id.is_empty() && turns.is_empty() && v2 > v);
        let l = append_line("island", "Hi", "Hello!", "qwen2.5:3b", &["Searching the web…".into()]);
        assert_eq!((l["cmd"].as_str(), l["surface"].as_str(), l["source"].as_str()), (Some("append"), Some("sidebar"), Some("island")));
    }
}
