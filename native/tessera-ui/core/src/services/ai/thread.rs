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
//! models, and with a start that stays the same from one request to the
//! next (28 Nov evening). Ollama keeps what it has read of a request and
//! reads only what differs after the longest common start, so a window
//! that slid by one exchange every turn (the old "last 6 turns") changed
//! the start every time and the whole thread was read again (3–8 s a turn
//! on the laptop). Now the window only grows: it starts at a block boundary
//! (`BLOCK` turns) and moves only once it has grown by a whole block,
//! keeping the newest `CARRY` turns; what's before it is one short line
//! ("Earlier in this chat, the user asked about: …", at most
//! `SUMMARY_CHARS`), which changes only when the window moves. So most
//! follow-ups only append: the last answer and the new question are read.
//! Each turn is cut to `TURN_CHARS`. No model writes the summary (that
//! would cost a turn of the model before every answer).

use serde_json::{json, Value};
use std::sync::Mutex;

/// The window moves in blocks of this many turns (4 exchanges)…
pub const BLOCK: usize = 8;
/// …keeping this many of the newest turns when it moves (2 exchanges)
pub const CARRY: usize = 4;
/// The most turns the window holds (just before it moves)
pub const KEEP: usize = BLOCK + CARRY - 1;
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

/// Where the window starts for a thread of `n` turns: a block boundary,
/// with at least `CARRY` turns after it (0 while the thread is short). It
/// moves only every `BLOCK` turns, so between moves the start stays put
pub fn window_start(n: usize) -> usize {
    (n.saturating_sub(CARRY) / BLOCK) * BLOCK
}

/// The thread as the model reads it before a new request: the summary line
/// (a system message, when there are turns before the window), then the
/// window's turns as user and assistant messages. Turns with no words (a
/// stopped answer) are left out
pub fn context(turns: &[Turn]) -> Vec<Value> {
    let turns: Vec<&Turn> = turns.iter().filter(|t| (t.role == "user" || t.role == "assistant") && !t.text.trim().is_empty()).collect();
    let mut start = window_start(turns.len());
    // (the window starts with a question, not an answer on its own)
    if turns.get(start).is_some_and(|t| t.role == "assistant") {
        start += 1;
    }
    let older: Vec<Turn> = turns[..start].iter().map(|t| (*t).clone()).collect();
    let mut out = Vec::new();
    let s = summary(&older);
    if !s.is_empty() {
        // (as a turn of the user's, answered, never a system message: Ollama
        // gathers every system message into the prompt's very start, before
        // the tools, so one changing here made it read everything again)
        out.push(json!({"role": "user", "content": s}));
        out.push(json!({"role": "assistant", "content": SUMMARY_ACK}));
    }
    for t in &turns[start..] {
        out.push(json!({"role": t.role, "content": cut(&t.text, TURN_CHARS)}));
    }
    out
}

/// The answer to the summary line
pub const SUMMARY_ACK: &str = "Noted.";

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
        // (40 turns: the window starts at turn 32, a block boundary; a
        // summary line, then turns 32-39)
        let c = context(&conv(40));
        assert_eq!(window_start(40), 32);
        assert_eq!(c.len(), 2 + 8);
        assert_eq!((c[0]["role"].as_str(), c[1]["content"].as_str()), (Some("user"), Some(SUMMARY_ACK)));
        let s = c[0]["content"].as_str().unwrap();
        assert!(s.starts_with("Earlier in this chat, the user asked about: question 15; question 14"), "{s}");
        assert!(s.chars().count() <= SUMMARY_CHARS + 1);
        assert_eq!(c[2]["content"], "question 16");
        assert_eq!(c[9]["content"], "answer 19");
        // (however long it grows, never more than KEEP turns)
        for n in 0..200 {
            assert!(context(&conv(n)).len() <= KEEP + 2, "{n}");
            // (never a system message: Ollama would move it to the start)
            assert!(context(&conv(n)).iter().all(|m| m["role"] != "system"), "{n}");
        }
        // (a long turn is cut)
        let mut t = conv(2);
        t[1].text = "word ".repeat(500);
        let c = context(&t);
        assert!(c[1]["content"].as_str().unwrap().chars().count() <= TURN_CHARS);
        assert!(c[1]["content"].as_str().unwrap().ends_with('…'));
        // (the whole request stays small: KEEP turns of TURN_CHARS and the line, under 9 KB)
        let mut big = conv(200);
        for x in &mut big {
            x.text = "x".repeat(5000);
        }
        assert!(serde_json::to_string(&context(&big)).unwrap().len() < 9000);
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
    fn the_start_stays_the_same_while_the_thread_grows() {
        // (the context for n turns is the start of the one for n + 2, except
        // when the window moves: once every BLOCK turns)
        let mut moves = 0;
        for n in (0..60).step_by(2) {
            let a = context(&conv(n));
            let b = context(&conv(n + 2));
            if b.len() >= a.len() && b[..a.len()] == a[..] {
                // (only appended: the last answer and the new question)
                assert_eq!(b.len(), a.len() + 2, "{n}");
            } else {
                moves += 1;
                // (it moved: the newest CARRY turns kept, the rest in the line)
                assert_eq!(b[1]["content"], SUMMARY_ACK);
                assert_eq!(b.len(), 2 + CARRY, "{n}");
            }
        }
        // (in 30 exchanges it moved 7 times, at 12, 20, … 60 turns)
        assert_eq!(moves, 7);
        assert_eq!((window_start(0), window_start(11), window_start(12), window_start(19), window_start(20)), (0, 0, 8, 8, 16));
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
