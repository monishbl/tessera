//! AI & Sidebar → Privacy (Rust only, 28 Nov): the apps whose text never
//! goes to a cloud model or the web (`ai.privateApps`, picked from the
//! installed apps; core services/ai/private.rs, which every AI feature
//! asks), the password managers that always are, and each feature's "Ask
//! before sending to a cloud model" in one list (the same settings their
//! own pages show).

use super::super::super::model::{btn, Ctx, Page, Row};
use super::super::accounts::field;
use serde_json::Value;
use tessera_core::services::ai::private;

/// Each feature's "don't ask" setting (true: sends without asking), as the list shows it
pub const ASKS: &[(&str, &str, &str)] = &[
    ("Assistant", "assistant.cloudNoAsk", "When there's no model on this computer"),
    ("Voice commands", "voice.cloudNoAsk", "What the built-in commands don't know"),
    ("Text actions", "textActions.dontAskCloud", "Rewrite, summarise, translate a selection"),
    ("Live Translate in Circle to Search", "translate.noAskCircle", "Each time you translate"),
    ("Live captions", "translate.noAskCaptions", "Once until you log out"),
    ("Notification digest", "digest.dontAsk", "Each time, before a digest leaves this computer"),
];

/// An app as the list shows it: its name, and what's listed for it
#[derive(Clone, Debug, PartialEq)]
pub struct Listed {
    pub name: String,
    pub entries: Vec<String>,
}

/// The list's entries grouped by the app they name (`name_of`: an entry's
/// app, by window class, desktop id or name), in the list's order
pub fn grouped(list: &[String], name_of: impl Fn(&str) -> Option<String>) -> Vec<Listed> {
    let mut out: Vec<Listed> = Vec::new();
    for e in list.iter().filter(|e| !e.trim().is_empty()) {
        let name = name_of(e.trim()).unwrap_or_else(|| e.trim().to_string());
        match out.iter_mut().find(|l| l.name.eq_ignore_ascii_case(&name)) {
            Some(l) => l.entries.push(e.clone()),
            None => out.push(Listed { name, entries: vec![e.clone()] }),
        }
    }
    out
}

/// Apps that match the search (by name or class), not listed already, at most `most`
pub fn matches(apps: &[(String, String)], q: &str, listed: &[String], most: usize) -> Vec<(String, String)> {
    let q = q.trim().to_lowercase();
    if q.is_empty() {
        return Vec::new();
    }
    apps.iter()
        .filter(|(class, name)| (name.to_lowercase().contains(&q) || class.to_lowercase().contains(&q)) && !listed.iter().any(|l| l.eq_ignore_ascii_case(class) || l.eq_ignore_ascii_case(name)))
        .take(most)
        .cloned()
        .collect()
}

fn strings(v: Vec<String>) -> Value {
    Value::Array(v.into_iter().map(Value::from).collect())
}

pub fn page(cx: &mut Ctx, p: &mut Page) {
    p.title = "Privacy".into();
    cx.want("apps");
    cx.want("clients");
    let shell = cx.shell;
    let apps = shell.get::<crate::services::apps::Apps>();
    let list = cx.list("ai.privateApps");
    let name_of = |e: &str| apps.and_then(|a| a.entry_for(e)).map(|x| x.name.clone());

    // ── The private apps ──
    let mut rows = Vec::new();
    for l in grouped(&list, name_of) {
        let gone = l.entries.clone();
        let id = cx.on(move |cx, _| {
            let now = private::removed(&cx.list("ai.privateApps"), &gone);
            cx.set("ai.privateApps", strings(now));
        });
        rows.push(Row::new(l.name.clone()).detail(l.entries.join(", ")).buttons(vec![btn("Remove")], id));
    }
    let g = p.group("Private apps");
    g.footer("Nothing from these apps goes to a cloud model or the web: not their selected text, their windows, their notifications or what you ask while they're in front. A model on this computer can still be used.");
    if rows.is_empty() {
        g.row(Row::text("No apps yet. Find one below."));
    }
    for r in rows {
        g.row(r);
    }
    g.row(Row::new("Password managers").icon("lock-key").detail(format!("Always private: {}", private::ALWAYS_PRIVATE_NAMES)));

    // ── Add one: open apps first, then the installed ones ──
    let q = cx.local_s("ai.priv.q");
    let mut known: Vec<(String, String)> = Vec::new();
    let open: Vec<String> = shell.get::<crate::services::clients::Windows>().map(|w| w.clients.iter().filter(|c| c.mapped).map(|c| c.class.clone()).collect()).unwrap_or_default();
    for c in open {
        if c.is_empty() || tessera_core::wm::own_window(&c.to_lowercase()) || known.iter().any(|k| k.0 == c) {
            continue;
        }
        let n = name_of(&c).unwrap_or_else(|| c.clone());
        known.push((c, n));
    }
    if let Some(a) = apps {
        for e in a.entries.iter().filter(|e| !e.no_display) {
            let class = if e.wm_class.is_empty() { e.id.clone() } else { e.wm_class.clone() };
            if !class.is_empty() && !known.iter().any(|k| k.0.eq_ignore_ascii_case(&class)) {
                known.push((class, e.name.clone()));
            }
        }
    }
    let found = matches(&known, &q, &list, 8);
    let first = found.first().cloned();
    let enter = super::super::accounts::action(move |cx, a| {
        let (class, name) = match &first {
            Some(f) => f.clone(),
            None => (a.s.trim().to_string(), String::new()),
        };
        if !class.is_empty() {
            let now = private::added(&cx.list("ai.privateApps"), &private::entries_for(&class, &name));
            cx.set("ai.privateApps", strings(now));
            cx.local_set("ai.priv.q", "");
        }
    });
    let mut rows = vec![field(cx, "ai.priv.q", "Find an app", "Signal, Bank…", 240.0, false, Some(enter)).detail("Type an app's name, or a window class")];
    for (class, name) in &found {
        let (c, n) = (class.clone(), name.clone());
        let id = cx.on(move |cx, _| {
            let now = private::added(&cx.list("ai.privateApps"), &private::entries_for(&c, &n));
            cx.set("ai.privateApps", strings(now));
            cx.local_set("ai.priv.q", "");
        });
        rows.push(Row::new(name.clone()).detail(class.clone()).buttons(vec![btn("Make private")], id));
    }
    let typed = q.trim().to_string();
    if !typed.is_empty() && found.is_empty() {
        let t = typed.clone();
        let id = cx.on(move |cx, _| {
            let now = private::added(&cx.list("ai.privateApps"), &[t.clone()]);
            cx.set("ai.privateApps", strings(now));
            cx.local_set("ai.priv.q", "");
        });
        rows.push(Row::new(format!("No app called “{typed}”")).detail("Add it as a window class: an app whose window has that class is private").buttons(vec![btn("Add")], id));
    }
    let g = p.group("Add a private app");
    for r in rows {
        g.row(r);
    }

    // ── Asking before the cloud, every feature together ──
    let mut rows = Vec::new();
    for (label, key, detail) in ASKS {
        let ask = !cx.b(key);
        let t = cx.toggle(key);
        rows.push(Row::new(*label).detail(*detail).switch(ask, t));
    }
    let g = p.group("Ask before sending to a cloud model");
    g.footer("“Send to <model>?” before anything leaves this computer, with Send and Not now. Turned off, that feature sends without asking. A model on this computer never asks.");
    for r in rows {
        g.row(r);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn listed_apps_by_name() {
        let list: Vec<String> = ["org.keepassxc.KeePassXC", "KeePassXC", "Signal", "bank"].iter().map(|s| s.to_string()).collect();
        let name_of = |e: &str| match e.to_lowercase().as_str() {
            "org.keepassxc.keepassxc" | "keepassxc" => Some("KeePassXC".to_string()),
            "signal" => Some("Signal".to_string()),
            _ => None,
        };
        let g = grouped(&list, name_of);
        assert_eq!(g.len(), 3);
        assert_eq!(g[0], Listed { name: "KeePassXC".into(), entries: vec!["org.keepassxc.KeePassXC".into(), "KeePassXC".into()] });
        assert_eq!(g[2].name, "bank");
    }

    #[test]
    fn the_search_finds_apps_not_listed_yet() {
        let apps: Vec<(String, String)> = [("signal", "Signal"), ("org.mozilla.firefox", "Firefox"), ("org.gnome.Calculator", "Calculator")].iter().map(|(a, b)| (a.to_string(), b.to_string())).collect();
        assert_eq!(matches(&apps, "fire", &[], 8), vec![("org.mozilla.firefox".to_string(), "Firefox".to_string())]);
        assert!(matches(&apps, "sig", &["Signal".to_string()], 8).is_empty());
        assert!(matches(&apps, "  ", &[], 8).is_empty());
        assert_eq!(matches(&apps, "o", &[], 1).len(), 1);
    }

    #[test]
    fn every_feature_asks() {
        // (the six features that can send to the cloud, each with its own key)
        let keys: std::collections::HashSet<&str> = ASKS.iter().map(|a| a.1).collect();
        assert_eq!(keys.len(), ASKS.len());
        assert_eq!(ASKS.len(), 6);
    }
}
