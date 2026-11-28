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

/// The system prompt (28 Nov evening): who it is, what it can do, how it
/// answers: warm, brief and specific, no "How can I assist you today?"
/// (said five times in a row on 28 Nov), no greeting, the question
/// answered. The same all day for everyone asking (`today`: the date, no
/// time; `name`: what the person is called, "" none): Ollama keeps what it
/// has read of a prompt, so an unchanged start (this, then the tools) is
/// read once, when the assistant opens, not before every answer. The
/// clipboard rule is always in it (it changed the prompt before).
pub fn system_prompt(today: &str, name: &str) -> String {
    let mut s = String::from("You are Tessera's assistant, part of the Tessera desktop on this Linux computer.");
    let name = name.trim();
    if !name.is_empty() && name.chars().count() <= 40 && !name.chars().any(char::is_control) {
        s += &format!(" You're talking with {name}.");
    }
    s += " You can open apps and websites (in any browser), switch, close and tile windows, change spaces, \
          set volume, brightness, Wi-Fi, Bluetooth, Focus and dark mode, control media, set timers and reminders, \
          type or press keys in the app in front, check the weather, the calendar, the web and system facts \
          (read-only commands), and look at the screen when asked. \
          Be warm, brief and specific: answer exactly what was asked, in one to three short sentences of plain text. \
          Don't greet, don't offer help, and never end with a question like \"How can I help?\". \
          When asked to do something, call the tool at once, then say in a few words what you did. \
          For small talk or what you know, just answer. Never make up a tool's result; if you can't do it, say so. \
          You never delete or change files. The clipboard is read only when the user says \"use clipboard\".";
    s += &format!(" Today is {today}.");
    s
}

/// The time, said just before a request that needs it (after the cached start)
pub fn time_note(clock: &str) -> Value {
    json!({"role": "system", "content": format!("The time is {clock}.")})
}

/// The request needs the time (the clock, the day, how long until…): only
/// then does the time note go with it. Every note left behind in the
/// conversation's middle is read again by the next request (it isn't in
/// the thread), so most requests go without one
pub fn needs_clock(request: &str) -> bool {
    let r = format!(" {} ", request.to_lowercase().replace(['?', '!', ',', '.'], " "));
    [" time", "clock", " hour", "o'clock", " late", " early", " today", "tonight", "tomorrow", "yesterday", " date", " day ", " days", "weekend", " week", " when ", "how long", "until", " till", " morning", "afternoon", "evening", " now "].iter().any(|k| r.contains(k))
}

/// A request's messages (28 Nov, the one thread): the system prompt (the
/// same all day: read once by Ollama), the shared thread bounded
/// (thread::context: a window that only grows, moving in blocks, so the
/// start is the same as last time), the time in a note only when it's
/// needed, then the request. The thread's last turn is left out when it's
/// this very question (the sidebar shows it, and so mirrors it, before the
/// loop is asked)
pub fn request_messages(system: Value, turns: &[Turn], request: &str, clock: &str) -> Vec<Value> {
    let mut t: Vec<Turn> = turns.to_vec();
    if t.last().is_some_and(|x| x.role == "user" && x.text.trim() == request.trim()) {
        t.pop();
    }
    let mut out = vec![system];
    out.extend(thread::context(&t));
    // (the time inside the question, never as a system message: Ollama
    // gathers every system message into the prompt's very start, before
    // the tools, so a note there made it read the whole prompt again)
    let content = if needs_clock(request) { format!("{request}\n\n({})", time_note(clock)["content"].as_str().unwrap_or("")) } else { request.to_string() };
    out.push(json!({"role": "user", "content": content}));
    out
}

/// The request asks for something to be done (an order, not a question):
/// "open …", "turn …", "set …", "play" …
pub fn is_command(request: &str) -> bool {
    const VERBS: &[&str] = &[
        "open", "close", "quit", "launch", "start", "turn", "switch", "set", "make", "play", "pause", "resume", "stop", "skip", "next", "mute", "unmute", "tile", "snap", "move", "go",
        "type", "press", "enable", "disable", "remind", "lock", "maximize", "maximise", "show", "put", "change", "increase", "decrease", "lower", "raise",
    ];
    let low = request.trim().to_lowercase();
    let first = low.split(|c: char| !c.is_alphanumeric()).find(|w| !w.is_empty() && !["please", "hey", "tessera", "can", "could", "you", "just", "now", "ok", "okay"].contains(w)).unwrap_or("");
    VERBS.contains(&first)
}

/// The answer says something was done ("Wi-Fi is now disabled", "Timer set
/// for 10 minutes", "Opening YouTube…") without saying it couldn't
pub fn claims_done(answer: &str) -> bool {
    const SAID: &[&str] = &[
        " is now ", " are now ", "i've turned", "i have turned", "i turned", "i've set", "i have set", "timer set", "timer is set", "timer has been", "reminder set", "reminder is set",
        "i've opened", "i have opened", "opened ", "i've muted", "muted", "now playing", "i've paused", "paused", "skipped", "skipping to", "switched to", "switching to", "i've switched",
        "turning on", "turning off", "turning the", "turned on", "turned off", "setting a timer", "setting the", "opening ", "pausing", "muting", "adjusting", "toggling", "launching",
        "closing ", "i've closed", "closed ", "i've started", "starting a timer", "enabled", "disabled", "has been set", "have been set", "done.", "activated", "deactivated", "tiled",
        "moved the", "typed", "pressed",
    ];
    const BUT: &[&str] = &["can't", "cannot", "couldn't", "could not", "unable", "not able", "don't have", "won't", "isn't possible", "not possible", "didn't"];
    let a = format!(" {} ", answer.to_lowercase().replace('’', "'"));
    SAID.iter().any(|s| a.contains(s)) && !BUT.iter().any(|b| a.contains(b))
}

/// What's said instead of a claim the model made without doing it
pub const NOT_DONE: &str = "I didn't do that. Want me to?";

/// The request asks about something only a tool knows (the screen, the
/// weather, the calendar, this computer's battery, disk or memory)
pub fn needs_lookup(request: &str) -> bool {
    let r = format!(" {} ", request.to_lowercase());
    ["my screen", "the screen", "on screen", "this window", "weather", "forecast", "temperature outside", "my calendar", "my schedule", "battery", "disk space", "free space", "memory is free", "how much ram", "how much memory"]
        .iter()
        .any(|k| r.contains(k))
}

/// The answer says it couldn't, or asks back (not a made-up fact)
pub fn holds_back(answer: &str) -> bool {
    let a = answer.to_lowercase().replace('’', "'");
    ["can't", "cannot", "couldn't", "could not", "unable", "not able", "don't have", "didn't", "don't know"].iter().any(|b| a.contains(b)) || a.trim_end().ends_with('?')
}

/// What's said instead of facts made up with no tool run
pub const NOT_CHECKED: &str = "I didn't check that. Want me to look?";

/// A local answer with no tool run this turn, honest or not: None it's
/// fine; Some(true) it claims an action (try the fast path, else NOT_DONE);
/// Some(false) it makes up what only a tool knows (NOT_CHECKED)
pub fn dishonest(request: &str, answer: &str) -> Option<bool> {
    if is_command(request) && claims_done(answer) {
        return Some(true);
    }
    if needs_lookup(request) && !holds_back(answer) {
        return Some(false);
    }
    None
}

/// What a small model adds that nobody asked for, taken off the answer's
/// end ("How can I assist you today?", "Let me know if…"), unless it's all
/// there is
pub fn tidy(answer: &str) -> String {
    const FILLER: &[&str] = &[
        "how can i assist", "how can i help", "how may i help", "how may i assist", "what can i do for you", "is there anything else", "anything else i can", "let me know if", "feel free to ask",
        "feel free to let me know", "i'm here to help", "i am here to help", "happy to help", "hope this helps", "what would you like to do", "what else can i",
    ];
    let t = answer.trim();
    let mut keep = t.to_string();
    loop {
        let body = keep.trim_end();
        // (the last sentence: after the last . ! or ? before the end)
        let cut = body.trim_end_matches(['.', '!', '?', ' ']).rfind(['.', '!', '?', '\n']).map(|i| i + 1).unwrap_or(0);
        let last = body[cut..].trim().to_lowercase();
        if cut == 0 || last.is_empty() || !FILLER.iter().any(|f| last.contains(f)) {
            break;
        }
        keep = body[..cut].trim_end().to_string();
    }
    if keep.trim().is_empty() {
        t.to_string()
    } else {
        keep
    }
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
        assert!(system_prompt("Friday 28 November 2026", "").contains("use clipboard"));
        assert!(system_prompt("Friday 28 November 2026", "Monish").contains("You're talking with Monish."));
        assert!(!system_prompt("Friday 28 November 2026", "").contains("talking with"));
    }

    #[test]
    fn the_prompts_start_stays_the_same() {
        // (the start of every request is the same all day, so Ollama reads
        // it once: the clock goes in a note after it)
        assert_eq!(system_prompt("Friday 28 November 2026", ""), system_prompt("Friday 28 November 2026", ""));
        let p = system_prompt("Friday 28 November 2026", "");
        assert!(!p.chars().zip(p.chars().skip(1)).any(|(a, b)| a.is_ascii_digit() && b == ':'), "no clock in it");
        assert_eq!(time_note("18:05")["content"], "The time is 18:05.");
        assert_eq!(time_note("18:05")["role"], "system");
        // (and it's short: some 200 tokens)
        assert!(p.len() < 1300, "{}", p.len());
        // (it says what it is and what it can do, and not to greet or offer help)
        assert!(p.starts_with("You are Tessera's assistant"));
        assert!(p.contains("Don't greet") && p.contains("never delete or change files"));
    }

    #[test]
    fn boilerplate_is_taken_off() {
        assert_eq!(tidy("Hello! How can I assist you today?"), "Hello!");
        assert_eq!(tidy("Opened Firefox. Let me know if you need anything else!"), "Opened Firefox.");
        assert_eq!(tidy("Canberra is the capital. Is there anything else I can help you with? I'm here to help."), "Canberra is the capital.");
        assert_eq!(tidy("How can I help?"), "How can I help?");
        assert_eq!(tidy("It's 4 °C and clear."), "It's 4 °C and clear.");
        // (in the middle it stays: it's part of the answer)
        assert_eq!(tidy("Let me know if it rains, I said. It did."), "Let me know if it rains, I said. It did.");
    }

    #[test]
    fn claims_without_a_tool_are_caught() {
        // (Ministral 3, 28 Nov: "Wi-Fi is now disabled", "Timer set" with no tool called)
        for a in ["Turning off Wi-Fi. Wi-Fi is now disabled.", "Timer set for 10 minutes.", "Opening YouTube in Zen browser now.", "Okay, I've turned on Do Not Disturb.", "Okay, muting the sound.", "Skipping to the next song.", "Okay, I’ve tiled the window to the left."] {
            assert!(claims_done(a), "{a}");
        }
        for a in ["I can't turn off Wi-Fi from here.", "Canberra.", "Why don't scientists trust atoms? Because they make up everything!", "I couldn't open it: there's no browser called Zen.", "Sure, which app?"] {
            assert!(!claims_done(a), "{a}");
        }
        assert!(is_command("Turn off Wi-Fi"));
        assert!(is_command("please set a timer for 10 minutes"));
        assert!(is_command("Hey Tessera, open Firefox"));
        assert!(!is_command("What's the weather like today?"));
        assert!(!is_command("Tell me a joke"));
        assert!(!is_command("How much disk space do I have?"));
        // (made-up facts: Ministral 3's weather and screen with no tool run)
        assert_eq!(dishonest("What's the weather like today?", "Today it's partly cloudy with a high of 18°C."), Some(false));
        assert_eq!(dishonest("What is on my screen?", "The screen shows a Firefox window with a search page."), Some(false));
        assert_eq!(dishonest("What is on my screen?", "I can't see your screen from here."), None);
        assert_eq!(dishonest("Turn off Wi-Fi", "Wi-Fi is now disabled."), Some(true));
        assert_eq!(dishonest("Tell me a joke", "Atoms make up everything."), None);
        assert_eq!(dishonest("What's the capital of Australia?", "Canberra."), None);
    }

    #[test]
    fn the_clock_only_when_its_needed() {
        assert!(needs_clock("What time is it?"));
        assert!(needs_clock("what's on my calendar tomorrow"));
        assert!(needs_clock("How long until 5 pm?"));
        assert!(!needs_clock("Open YouTube on Zen browser."));
        assert!(!needs_clock("Hello!"));
        assert!(!needs_clock("What's the capital of Australia?"));
        assert!(!needs_clock("Set the volume to 30%"));
    }

    #[test]
    fn a_request_reads_the_shared_thread_bounded() {
        let sys = json!({"role": "system", "content": system_prompt("Friday 28 November 2026", "")});
        let turns: Vec<Turn> = (0..30).map(|i| Turn::new(if i % 2 == 0 { "user" } else { "assistant" }, &format!("turn {i}"), "island")).collect();
        let m = request_messages(sys.clone(), &turns, "And then?", "18:05");
        // (the prompt first, the same as every surface's; a summary line, the
        // window (30 turns: from 24), the request; no time note: not needed)
        assert_eq!(m[0], sys);
        assert_eq!(m.len(), 1 + 2 + 6 + 1);
        assert_eq!(m.last().unwrap()["content"], "And then?");
        // (only the first message is a system one: Ollama moves every system
        // message to the start, before the tools)
        assert!(m[1..].iter().all(|x| x["role"] != "system"));
        // (asked about the time: it's said inside the question)
        let m = request_messages(sys.clone(), &turns, "What time is it?", "18:05");
        assert_eq!(m.last().unwrap()["content"], "What time is it?\n\n(The time is 18:05.)");
        assert!(m[1..].iter().all(|x| x["role"] != "system"));
        // (asked in the sidebar: its question, already in the thread, isn't sent twice)
        let mut t = turns[..4].to_vec();
        t.push(Turn::new("user", "Hello.", "sidebar"));
        let m = request_messages(sys.clone(), &t, "Hello.", "18:05");
        assert_eq!(m.iter().filter(|x| x["content"] == "Hello.").count(), 1);
        assert_eq!(m.len(), 1 + 4 + 1);
        // (a cloud model gets the same thread, as {role, text})
        let c = cloud_messages(&t, "Hello.");
        assert_eq!(c.len(), 5);
        assert_eq!(c.last().unwrap(), &json!({"role": "user", "text": "Hello."}));
    }

    #[test]
    fn follow_ups_only_append() {
        // (the context stays the same from one request to the next: request
        // n+1's messages start with request n's, minus its question, plus
        // the answer: so Ollama reads only the last answer and the new
        // question. The window moves once every thread::BLOCK turns)
        let sys = json!({"role": "system", "content": system_prompt("Saturday 28 November 2026", "")});
        let mut thread_turns: Vec<Turn> = Vec::new();
        let mut appended = 0;
        for i in 0..20 {
            let q = format!("question {i}");
            let m = request_messages(sys.clone(), &thread_turns, &q, "18:05");
            thread_turns.push(Turn::new("user", &q, "island"));
            thread_turns.push(Turn::new("assistant", &format!("answer {i}"), "island"));
            let next = request_messages(sys.clone(), &thread_turns, "and then", "18:06");
            // (everything before this request's question is the next one's start)
            let before_q = &m[..m.len() - 1];
            if next.len() > before_q.len() && next[..before_q.len()] == *before_q {
                appended += 1;
                assert_eq!(next[before_q.len()]["content"], q.as_str());
            }
        }
        // (16 of 20 follow-ups only appended; the window moved in the other 4)
        assert!(appended >= 16, "{appended}");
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
