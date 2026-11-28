//! The centre assistant before anything is asked (28 Nov, "a cute
//! assistant menu"): a greeting for the time of day, three
//! suggestions from what's around you (the text selected, the clipboard,
//! the app in front, today's calendar), and the last exchanges of the one
//! thread to pick up again. Spotlight's centre view draws them (core
//! assistant.slint AsstCentre's home); picking one is `assistant.starter
//! [id]` / `assistant.recall [i]` (mod.rs).
//!
//! Privacy (ai.privateApps): with a private app in front nothing of the
//! selection, the clipboard or the app is offered (the clipboard's owner
//! can't be known, so it's left out too). The chips never show what was
//! selected or copied: only what they'd do with it.
//!
//! Pure functions: tested below.

use serde_json::{json, Value};
use tessera_core::services::ai::thread::Turn;

/// At most this many suggestions (one row of equal chips in the centre)
pub const MOST: usize = 3;
/// What's selected or copied that's asked about, at most (characters)
pub const TEXT_MOST: usize = 4000;

/// What's around as the assistant opens
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Ctx {
    pub selection: String,
    pub clipboard: String,
    /// the app in front, as named to you ("Firefox"); "" none
    pub app: String,
    /// that app is in ai.privateApps
    pub private: bool,
    /// the hour now, 0..23
    pub hour: u32,
}

/// One suggestion
#[derive(Clone, Debug, PartialEq)]
pub struct Starter {
    /// sel | clip | app | today | plan | write | timer
    pub id: &'static str,
    pub title: String,
    /// a Phosphor name
    pub icon: &'static str,
}

/// "Good morning" … by the hour, and the question after it
pub fn greeting(hour: u32) -> String {
    let part = match hour {
        5..=11 => "Good morning",
        12..=17 => "Good afternoon",
        18..=22 => "Good evening",
        _ => "Hi there",
    };
    format!("{part}, what can I do?")
}

fn some(t: &str) -> bool {
    t.trim().chars().count() >= 2
}

/// The suggestions, most useful first, at most MOST
pub fn starters(c: &Ctx) -> Vec<Starter> {
    let mut out = Vec::new();
    let open = !c.private;
    if open && some(&c.selection) {
        out.push(Starter { id: "sel", title: "Explain what's selected".into(), icon: "text-aa" });
    }
    if open && some(&c.clipboard) && c.clipboard.trim() != c.selection.trim() {
        out.push(Starter { id: "clip", title: "Summarise what you copied".into(), icon: "clipboard-text" });
    }
    if open && !c.app.trim().is_empty() {
        out.push(Starter { id: "app", title: format!("Tips for {}", c.app.trim()), icon: "app-window" });
    }
    out.push(Starter { id: "today", title: "What's on today?".into(), icon: "calendar-blank" });
    if c.hour < 15 {
        out.push(Starter { id: "plan", title: "Help me plan my day".into(), icon: "list-checks" });
    } else {
        out.push(Starter { id: "write", title: "Help me write a message".into(), icon: "note-pencil" });
    }
    out.push(Starter { id: "timer", title: "Set a 10-minute timer".into(), icon: "timer" });
    out.truncate(MOST);
    out
}

fn cut(t: &str, most: usize) -> String {
    t.trim().chars().take(most).collect()
}

/// What a suggestion asks ("" an id it doesn't know, or one whose text is gone)
pub fn prompt(id: &str, c: &Ctx) -> String {
    match id {
        "sel" if !c.private && some(&c.selection) => format!("Explain this:\n\n{}", cut(&c.selection, TEXT_MOST)),
        "clip" if !c.private && some(&c.clipboard) => format!("Summarise this:\n\n{}", cut(&c.clipboard, TEXT_MOST)),
        "app" if !c.private && !c.app.trim().is_empty() => format!("Give me three short tips for using {}.", c.app.trim()),
        "today" => "What's on my calendar today?".into(),
        "plan" => "Help me plan the rest of my day.".into(),
        "write" => "Help me write a short, friendly message.".into(),
        "timer" => "Set a timer for 10 minutes".into(),
        _ => String::new(),
    }
}

/// The last exchanges of the thread (newest first, at most `n`): (question, answer)
pub fn recent(turns: &[Turn], n: usize) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let mut i = turns.len();
    while i > 0 && out.len() < n {
        i -= 1;
        if turns[i].role == "assistant" && i > 0 && turns[i - 1].role == "user" {
            out.push((turns[i - 1].text.trim().to_string(), turns[i].text.trim().to_string()));
            i -= 1;
        }
    }
    out
}

/// The home's part of the state
pub fn to_json(c: &Ctx, turns: &[Turn]) -> Value {
    let starters: Vec<Value> = starters(c).iter().map(|s| json!({"id": s.id, "title": s.title, "icon": s.icon})).collect();
    let recent: Vec<Value> = recent(turns, 2).iter().enumerate().map(|(i, (q, a))| json!({"i": i, "question": q, "answer": a})).collect();
    json!({"greeting": greeting(c.hour), "starters": starters, "recent": recent})
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_greeting_for_the_time_of_day() {
        assert_eq!(greeting(8), "Good morning, what can I do?");
        assert_eq!(greeting(13), "Good afternoon, what can I do?");
        assert_eq!(greeting(20), "Good evening, what can I do?");
        assert_eq!(greeting(2), "Hi there, what can I do?");
    }

    #[test]
    fn suggestions_from_whats_around() {
        let c = Ctx { selection: "a long sentence".into(), clipboard: "copied words".into(), app: "Firefox".into(), private: false, hour: 9 };
        let s = starters(&c);
        assert_eq!(s.iter().map(|s| s.id).collect::<Vec<_>>(), ["sel", "clip", "app"]);
        assert_eq!(s[2].title, "Tips for Firefox");
        // (the chips never show what was selected or copied)
        assert!(s.iter().all(|s| !s.title.contains("long sentence") && !s.title.contains("copied words")));
        assert!(prompt("sel", &c).ends_with("a long sentence"));
        assert!(prompt("clip", &c).ends_with("copied words"));
        // nothing around: the day's, three or four
        let s = starters(&Ctx { hour: 9, ..Default::default() });
        assert_eq!(s.iter().map(|s| s.id).collect::<Vec<_>>(), ["today", "plan", "timer"]);
        let s = starters(&Ctx { hour: 19, ..Default::default() });
        assert_eq!(s.iter().map(|s| s.id).collect::<Vec<_>>(), ["today", "write", "timer"]);
        // (the same text selected and copied: once)
        let c = Ctx { selection: "same".into(), clipboard: "same".into(), hour: 19, ..Default::default() };
        assert_eq!(starters(&c).iter().filter(|s| s.id == "clip").count(), 0);
    }

    #[test]
    fn a_private_app_offers_nothing_of_its_own() {
        let c = Ctx { selection: "secret".into(), clipboard: "password".into(), app: "KeePassXC".into(), private: true, hour: 9 };
        let s = starters(&c);
        assert!(s.iter().all(|s| !matches!(s.id, "sel" | "clip" | "app")));
        assert!(s.iter().all(|s| !s.title.contains("KeePassXC")));
        // (and asking for them anyway asks nothing)
        assert_eq!(prompt("sel", &c), "");
        assert_eq!(prompt("clip", &c), "");
        assert_eq!(prompt("app", &c), "");
        assert_eq!(prompt("nope", &c), "");
    }

    #[test]
    fn the_last_exchanges_newest_first() {
        let t = |r: &str, x: &str| Turn::new(r, x, "island");
        let turns = vec![t("user", "q1"), t("assistant", "a1"), t("user", "q2"), t("assistant", "a2"), t("user", "q3 unanswered")];
        assert_eq!(recent(&turns, 2), vec![("q2".to_string(), "a2".to_string()), ("q1".to_string(), "a1".to_string())]);
        assert_eq!(recent(&turns, 1).len(), 1);
        assert!(recent(&[], 2).is_empty());
        let j = to_json(&Ctx { hour: 9, ..Default::default() }, &turns);
        assert_eq!(j["recent"][0]["question"], "q2");
        assert_eq!(j["greeting"], "Good morning, what can I do?");
    }
}
