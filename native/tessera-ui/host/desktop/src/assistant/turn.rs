//! The tool loop's bookkeeping, apart from the requests (tested below): how
//! many tool calls a request may still make (Settings → Assistant, 1–10,
//! 5 by default), what the model's reply leads to, and what's said when the
//! budget runs out.

use serde_json::{json, Value};
use tessera_core::services::ai::ollama::{Call, Reply};
use tessera_core::services::ai::thread::{self, Turn};

/// What happens after a reply
#[derive(Clone, Debug, PartialEq)]
pub enum Next {
    /// the answer
    Answer(String),
    /// run these (within the budget)
    Tools(Vec<Call>),
    /// it wants more than the budget: run these last ones, then one more
    /// turn without tools for the answer
    ToolsThenFinish(Vec<Call>),
    /// the budget is spent: one more turn without tools for the answer
    Finish,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Budget {
    pub limit: usize,
    pub used: usize,
    /// the last turn, without tools, has been asked for
    pub finishing: bool,
}

impl Budget {
    pub fn new(limit: usize) -> Budget {
        Budget { limit: limit.clamp(1, 10), used: 0, finishing: false }
    }

    pub fn left(&self) -> usize {
        self.limit.saturating_sub(self.used)
    }

    /// The model replied
    pub fn next(&mut self, r: &Reply) -> Next {
        if r.calls.is_empty() || self.finishing {
            return Next::Answer(r.content.clone());
        }
        let left = self.left();
        if left == 0 {
            self.finishing = true;
            return Next::Finish;
        }
        let take: Vec<Call> = r.calls.iter().take(left).cloned().collect();
        self.used += take.len();
        if r.calls.len() > take.len() {
            self.finishing = true;
            Next::ToolsThenFinish(take)
        } else {
            Next::Tools(take)
        }
    }
}

/// The turn that asks for the answer once the budget is spent
pub fn finish_note(limit: usize) -> Value {
    json!({"role": "user", "content": format!("(You have used all {limit} tool calls for this request. Don't call any more tools. Answer now, briefly, from what you have, and say what you did.)")})
}

/// What the card says when the model gave no answer at the end: what was done
pub fn report(done: &[(String, bool)], limit: usize, hit_limit: bool) -> String {
    let ok: Vec<&str> = done.iter().filter(|d| d.1).map(|d| d.0.as_str()).collect();
    let mut s = String::new();
    if hit_limit {
        s += &format!("I stopped after {limit} step{}.", if limit == 1 { "" } else { "s" });
    }
    if ok.is_empty() {
        if s.is_empty() {
            s += "I couldn't find an answer.";
        }
    } else {
        if !s.is_empty() {
            s.push(' ');
        }
        s += &format!("Done: {}.", ok.join(", "));
    }
    s
}

/// The model's tool call as the conversation keeps it
pub fn assistant_turn(content: &str, calls: &[Call]) -> Value {
    let mut m = json!({"role": "assistant", "content": content});
    if !calls.is_empty() {
        m["tool_calls"] = Value::Array(calls.iter().map(|c| json!({"function": {"name": c.name, "arguments": c.args}})).collect());
    }
    m
}

/// A tool's answer as the conversation keeps it
pub fn tool_turn(name: &str, text: &str) -> Value {
    json!({"role": "tool", "tool_name": name, "content": text})
}

/// Links in the answer's text (http and https, as written; punctuation after them left off)
pub fn links_in(text: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for w in text.split(|c: char| c.is_whitespace() || c == '<' || c == '>' || c == '"' || c == '(' || c == ')' || c == '[' || c == ']') {
        let w = w.trim_end_matches(['.', ',', ';', ':', '!', '?', '\'', '*']);
        if crate::screen::voice_intent::web_link(w) && !out.iter().any(|x| x == w) {
            out.push(w.to_string());
        }
    }
    out
}

/// An answer this long goes on in the sidebar ("Continue in sidebar")
pub const LONG: usize = 480;

pub fn is_long(answer: &str) -> bool {
    answer.chars().count() > LONG || answer.lines().count() > 8
}

/// The system prompt: what it is, what it may do, how it answers. The same
/// all day (`today`: the date, no time): Ollama keeps what it has read of a
/// prompt, so an unchanged start is read once, not before every answer
/// (with the minute in it, the whole prompt and every tool were read again
/// at each new minute). The time goes in a short note with the request
/// (`time_note`).
pub fn system_prompt(today: &str, clipboard: bool) -> String {
    let mut s = String::from(
        "You are Tessera's assistant on a Linux desktop. \
         Answer briefly: one to three short sentences, plain text, no markdown headings or tables. \
         Use a tool only when it's needed to do what was asked or to answer with facts you don't know; \
         for small talk or general knowledge, just answer. After using tools, say in a few words what you did. \
         Never make up tool results. If something can't be done with your tools, say so.",
    );
    s += &format!(" Today is {today}.");
    if !clipboard {
        s += " You can't read the clipboard unless the user says \"use clipboard\".";
    }
    s
}

/// The time, said just before a request (after the cached start)
pub fn time_note(clock: &str) -> Value {
    json!({"role": "system", "content": format!("The time is {clock}.")})
}

/// A request's messages (28 Nov, the one thread): the system prompt (the
/// same all day: read once by Ollama), the shared thread bounded
/// (thread::context: the last turns and a short line for the rest, the same
/// start as last time while it grows), the time in a note, then the request.
/// The thread's last turn is left out when it's this very question (the
/// sidebar shows it, and so mirrors it, before the loop is asked)
pub fn request_messages(system: Value, turns: &[Turn], request: &str, clock: &str) -> Vec<Value> {
    let mut t: Vec<Turn> = turns.to_vec();
    if t.last().is_some_and(|x| x.role == "user" && x.text.trim() == request.trim()) {
        t.pop();
    }
    let mut out = vec![system];
    out.extend(thread::context(&t));
    out.push(time_note(clock));
    out.push(json!({"role": "user", "content": request}));
    out
}

/// The same thread for a cloud model (no tools: models.rs's {role, text}), the request last
pub fn cloud_messages(turns: &[Turn], request: &str) -> Vec<Value> {
    let mut t: Vec<Turn> = turns.to_vec();
    if t.last().is_some_and(|x| x.role == "user" && x.text.trim() == request.trim()) {
        t.pop();
    }
    let mut out = thread::cloud_turns(&t);
    out.push(json!({"role": "user", "text": request}));
    out
}

/// How long a turn of the model on this computer may take before it's
/// given up, with an error row instead of "Thinking…" for ever
pub const TURN_LIMIT_S: u64 = 90;

/// A turn's watch went off: it's given up only if it's still that turn
/// (the same request and the same turn of it) and still waiting
pub fn timed_out(waiting: bool, gen: u64, turn: u64, watch_gen: u64, watch_turn: u64) -> bool {
    waiting && gen == watch_gen && turn == watch_turn
}

/// What the error row says when it's given up
pub fn too_slow(model: &str) -> String {
    format!("{model} took more than {TURN_LIMIT_S} s to answer, so it was stopped. Try again, or choose a smaller model in Settings → AI & Sidebar → Models.")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn call(n: &str) -> Call {
        Call { name: n.into(), args: json!({}) }
    }

    #[test]
    fn the_loop_stops_at_its_limit() {
        let mut b = Budget::new(5);
        let r = Reply { content: String::new(), calls: vec![call("a"), call("b")] };
        assert_eq!(b.next(&r), Next::Tools(vec![call("a"), call("b")]));
        assert_eq!(b.left(), 3);
        let r = Reply { content: String::new(), calls: vec![call("c"), call("d"), call("e"), call("f")] };
        // (four asked, three left: those three, then the answer without tools)
        assert_eq!(b.next(&r), Next::ToolsThenFinish(vec![call("c"), call("d"), call("e")]));
        assert_eq!(b.left(), 0);
        assert!(b.finishing);
        // (the last turn: whatever it asks for, it's the answer now)
        let r = Reply { content: "Done.".into(), calls: vec![call("g")] };
        assert_eq!(b.next(&r), Next::Answer("Done.".into()));
        assert_eq!(b.used, 5);
    }

    #[test]
    fn a_spent_budget_asks_for_the_answer() {
        let mut b = Budget::new(1);
        assert_eq!(b.next(&Reply { content: String::new(), calls: vec![call("a")] }), Next::Tools(vec![call("a")]));
        assert_eq!(b.next(&Reply { content: String::new(), calls: vec![call("b")] }), Next::Finish);
        assert!(b.finishing);
        // (limits outside 1–10 are brought in)
        assert_eq!(Budget::new(0).limit, 1);
        assert_eq!(Budget::new(99).limit, 10);
        // (no tools asked: the answer at once)
        assert_eq!(Budget::new(5).next(&Reply { content: "Hi".into(), calls: vec![] }), Next::Answer("Hi".into()));
    }

    #[test]
    fn what_it_did_when_it_has_no_answer() {
        let done = vec![("Setting a 10-minute timer".to_string(), true), ("Opening Foo".to_string(), false)];
        assert_eq!(report(&done, 5, true), "I stopped after 5 steps. Done: Setting a 10-minute timer.");
        assert_eq!(report(&done, 5, false), "Done: Setting a 10-minute timer.");
        assert_eq!(report(&[], 1, true), "I stopped after 1 step.");
        assert_eq!(report(&[], 5, false), "I couldn't find an answer.");
    }

    #[test]
    fn turns_kept_as_ollama_takes_them() {
        let t = assistant_turn("", &[Call { name: "set_timer".into(), args: json!({"minutes": 2}) }]);
        assert_eq!(t["tool_calls"][0]["function"]["arguments"]["minutes"], 2);
        assert!(assistant_turn("Hi", &[]).get("tool_calls").is_none());
        assert_eq!(tool_turn("x", "y")["role"], "tool");
        assert!(finish_note(5)["content"].as_str().unwrap().contains("5 tool calls"));
    }

    #[test]
    fn links_and_long_answers() {
        assert_eq!(links_in("See https://a.org/x. And (http://b.com) or ftp://c, https://a.org/x"), vec!["https://a.org/x", "http://b.com"]);
        assert!(!is_long("short"));
        assert!(is_long(&"word ".repeat(200)));
        assert!(system_prompt("Friday 28 November 2026", false).contains("use clipboard"));
        assert!(!system_prompt("Friday 28 November 2026", true).contains("use clipboard"));
    }

    #[test]
    fn the_prompts_start_stays_the_same() {
        // (the start of every request is the same all day, so Ollama reads
        // it once: the clock goes in a note after it)
        assert_eq!(system_prompt("Friday 28 November 2026", false), system_prompt("Friday 28 November 2026", false));
        let p = system_prompt("Friday 28 November 2026", false);
        assert!(!p.chars().zip(p.chars().skip(1)).any(|(a, b)| a.is_ascii_digit() && b == ':'), "no clock in it");
        assert_eq!(time_note("18:05")["content"], "The time is 18:05.");
        assert_eq!(time_note("18:05")["role"], "system");
        // (and it's short: a few hundred characters)
        assert!(system_prompt("Friday 28 November 2026", false).len() < 700);
    }

    #[test]
    fn a_request_reads_the_shared_thread_bounded() {
        let sys = json!({"role": "system", "content": system_prompt("Friday 28 November 2026", false)});
        let turns: Vec<Turn> = (0..30).map(|i| Turn::new(if i % 2 == 0 { "user" } else { "assistant" }, &format!("turn {i}"), "island")).collect();
        let m = request_messages(sys.clone(), &turns, "And then?", "18:05");
        // (the prompt first, the same as every surface's; a summary line, the
        // last six turns, the time, the request)
        assert_eq!(m[0], sys);
        assert_eq!(m.len(), 1 + 1 + thread::KEEP + 2);
        assert_eq!(m[m.len() - 2], time_note("18:05"));
        assert_eq!(m.last().unwrap()["content"], "And then?");
        // (asked in the sidebar: its question, already in the thread, isn't sent twice)
        let mut t = turns[..4].to_vec();
        t.push(Turn::new("user", "Hello.", "sidebar"));
        let m = request_messages(sys.clone(), &t, "Hello.", "18:05");
        assert_eq!(m.iter().filter(|x| x["content"] == "Hello.").count(), 1);
        assert_eq!(m.len(), 1 + 4 + 2);
        // (a cloud model gets the same thread, as {role, text})
        let c = cloud_messages(&t, "Hello.");
        assert_eq!(c.len(), 5);
        assert_eq!(c.last().unwrap(), &json!({"role": "user", "text": "Hello."}));
    }

    #[test]
    fn a_turn_that_never_answers_is_given_up() {
        // (the watch of turn 3 of request 7: given up while that turn still waits)
        assert!(timed_out(true, 7, 3, 7, 3));
        // (a later turn, a new request, or an answer already in: nothing)
        assert!(!timed_out(true, 7, 4, 7, 3));
        assert!(!timed_out(true, 8, 1, 7, 3));
        assert!(!timed_out(false, 7, 3, 7, 3));
        assert!(too_slow("qwen2.5:3b").contains("qwen2.5:3b") && too_slow("x").contains("90 s"));
    }
}
