//! Notifications → Digest (Rust only): the notification digest's switch,
//! when it sums up by itself, the AI it uses, the apps it includes, and the
//! apps that are private. The rules are core notify/digest.rs's; the apps
//! seen in the list come from host-desktop today/digest.rs
//! (`cx.feed["notify"]["digestApps"]`: [{name, included, private, messaging}]).

use super::super::super::model::{Ctx, Page, Row};
use super::{feed, idx};
use serde_json::Value;
use tessera_core::services::notify::digest as dg;

fn strings(v: Vec<String>) -> Value {
    Value::Array(v.into_iter().map(Value::from).collect())
}

/// "9:00, 18:30" as the field shows the saved times
pub fn times_text(times: &[String]) -> String {
    times.join(", ")
}

/// A list setting typed as names separated by commas: trimmed, once each
pub fn names_list(text: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for n in text.split(',').map(str::trim).filter(|n| !n.is_empty()) {
        if !out.iter().any(|x| x.eq_ignore_ascii_case(n)) {
            out.push(n.to_string());
        }
    }
    out
}

pub fn digest(cx: &mut Ctx, p: &mut Page) {
    p.title = "Digest".into();
    let on = cx.b("digest.enabled");
    let schedules = ["off", "every", "times", "both"];
    let schedule = cx.s("digest.schedule");
    let pick = cx.pick("digest.schedule", &schedules);
    let every = matches!(schedule.as_str(), "every" | "both");
    let timed = matches!(schedule.as_str(), "times" | "both");
    let hours = cx.f("digest.everyHours").max(1.0);
    let min = cx.i("digest.minUnread").max(1);
    let hn = cx.num("digest.everyHours", 1.0);
    let mn = cx.num("digest.minUnread", 1.0);
    let times = cx.list("digest.times");
    let tid = cx.on(|cx, a| {
        if a.i == 1 {
            let t = dg::parse_times(&a.s);
            if t != cx.list("digest.times") {
                cx.set("digest.times", strings(t));
            }
        }
    });
    let t = cx.toggle("digest.enabled");
    p.group("")
        .footer("Quiet messages and mail summed up in a few lines, in the island and at the top of Notification Center. Critical notifications are never included.")
        .row(Row::new("Notification digest").switch(on, t))
        .row(Row::new("Sum up by itself").visible(on).segmented(&["Off", "Every few hours", "At set times", "Both"], idx(&schedules, &schedule), pick).width(330.0))
        .row(
            Row::new("Every")
                .visible(on && every)
                .detail(format!("{} hours, while {min} or more are unread", hours.round()))
                .slider(hours, 1.0, 8.0, 1.0, hn)
                .width(220.0),
        )
        .row(Row::new("When unread").visible(on && every).detail(format!("{min} or more")).slider(min as f32, 2.0, 20.0, 1.0, mn).width(220.0))
        .row(Row::new("At").visible(on && timed).detail("Times like 9:00, 18:30").field(times_text(&times), "9:00, 18:30", tid))
        .row(Row::text("Or use Summarise at the top of Notification Center.").visible(on));

    // The AI: on this computer first
    let ask = !cx.b("digest.dontAsk");
    let ask_id = cx.on(|cx, _| {
        let v = cx.b("digest.dontAsk");
        cx.set("digest.dontAsk", !v);
    });
    // (the model: one of Ollama's, chosen as on AI & Sidebar → Models)
    let mut local = super::super::ai::models::feature_row(cx, tessera_core::services::ai::ollama::Feature::Digest);
    local.label = "Local model".into();
    p.group("AI")
        .footer("A model on this computer (Ollama) is used first, else your AI model from AI & Sidebar. Only app names, titles and text are sent, trimmed. Never pictures or buttons.")
        .row(Row::new("Ask before sending to a cloud model").detail("Each time, before a digest leaves this computer").switch(ask, ask_id))
        .row(local)
        .row(Row::link("Models", "ai/models").target("Which model each feature uses").icon("cpu").detail("Download models and choose one for every feature, in AI & Sidebar"))
        .dim(!on);

    // The apps it includes: those seen, and those chosen
    let apps: Vec<Value> = feed(cx)["digestApps"].as_array().cloned().unwrap_or_default();
    let mut rows: Vec<Row> = Vec::new();
    for a in apps {
        let name = a["name"].as_str().unwrap_or("").to_string();
        if name.is_empty() {
            continue;
        }
        let private = a["private"].as_bool().unwrap_or(false);
        let messaging = a["messaging"].as_bool().unwrap_or(false);
        let included = a["included"].as_bool().unwrap_or(false);
        let n = name.clone();
        let id = cx.on(move |cx, _| {
            let (apps, excluded) = dg::set_included(&cx.list("digest.apps"), &cx.list("digest.excluded"), &n, messaging, !included);
            cx.set("digest.apps", strings(apps));
            cx.set("digest.excluded", strings(excluded));
        });
        rows.push(Row::new(name).detail(if private { "Private: never sent" } else { "" }).switch(included && !private, id).enabled(!private));
    }
    let g = p.group("Include in digest");
    g.footer("Messaging and mail apps are in unless you turn them off. Apps show here once they've sent a notification.");
    if rows.is_empty() {
        g.row(Row::text("No apps yet."));
    }
    for r in rows {
        g.row(r);
    }
    g.dim(!on);

    // Private apps: nothing of theirs goes to any AI model (one list for
    // every AI feature, 28 Nov: AI & Sidebar → Privacy)
    let n = cx.list("ai.privateApps").len();
    p.group("").row(Row::link("Private apps", "ai/privacy").icon("shield-check").detail(match n {
        0 => "Only password managers so far: nothing of theirs is ever sent".to_string(),
        1 => "1 app, and password managers: nothing of theirs is ever sent".to_string(),
        n => format!("{n} apps, and password managers: nothing of theirs is ever sent"),
    }));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn typed_lists() {
        assert_eq!(names_list(" Signal, bank,, SIGNAL ,Mail"), vec!["Signal", "bank", "Mail"]);
        assert!(names_list(" , ").is_empty());
        assert_eq!(times_text(&["09:00".into(), "18:30".into()]), "09:00, 18:30");
    }
}
