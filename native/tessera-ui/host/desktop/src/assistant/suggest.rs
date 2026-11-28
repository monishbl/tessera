//! What the assistant's results panel offers for the words in its bar, as
//! you type (before Enter): the "Search in apps" rows that make sense for
//! them, and live suggestions, the apps and actions voice commands' rules
//! know (voice_intent: "Open Firefox", "Start a timer for 10 minutes").
//! The menu bar draws them (menubar assistant.rs, under the Tessera row);
//! picking one is `assistant.pick [id, words]` (mod.rs `pick`), so what a
//! row can do stays here: the searches, and a suggestion asked as if it
//! were typed (the same rules, the same confirmations).
//!
//! Pure functions of the words and the apps: tested below.

use crate::screen::voice_intent::{self as intent, find_app, normalize, Action};
use serde_json::{json, Value};
use tessera_core::services::apps::Entry;

/// At most this many live suggestions
pub const MOST_SUGGEST: usize = 4;

#[derive(Clone, Debug, PartialEq)]
pub struct Row {
    /// what a pick does: web | files | store | settings | sidebar | say:<words>
    pub id: String,
    /// apps ("Search in apps") | suggest
    pub section: &'static str,
    pub title: String,
    pub subtitle: String,
    /// an icon theme name (or a path) for the app's real icon; "" none
    pub icon: String,
    /// the Phosphor glyph when there's no icon (or it isn't found)
    pub glyph: &'static str,
    /// drawn as Tessera's own round glyph (Ask in sidebar)
    pub tessera: bool,
}

impl Row {
    pub fn to_json(&self) -> Value {
        json!({"id": self.id, "section": self.section, "title": self.title, "subtitle": self.subtitle, "icon": self.icon, "glyph": self.glyph, "tessera": self.tessera})
    }
}

/// The icons the "Search in apps" rows use: the file manager's (from its
/// desktop entry, found once), else the theme's usual names
#[derive(Clone, Debug)]
pub struct Icons {
    pub files: String,
}

impl Default for Icons {
    fn default() -> Self {
        Icons { files: "system-file-manager".into() }
    }
}

const QUESTION_LEADS: &[&str] = &[
    "what", "what's", "whats", "who", "who's", "why", "how", "how's", "when", "where", "which", "is", "are", "was", "were", "can", "could", "does", "do", "did", "should", "would", "will", "tell", "explain", "define",
    "summarize", "summarise", "write", "translate", "compare",
];

const FILE_WORDS: &[&str] = &[
    "file", "files", "folder", "folders", "document", "documents", "doc", "docs", "pdf", "pdfs", "photo", "photos", "picture", "pictures", "image", "images", "download", "downloads", "video", "videos",
    "spreadsheet", "presentation", "invoice", "receipt",
];

const STORE_WORDS: &[&str] = &["install", "uninstall", "app", "apps", "flatpak", "package", "packages", "store"];

const SETTINGS_WORDS: &[&str] = &[
    "settings", "setting", "preferences", "wifi", "wi", "bluetooth", "network", "vpn", "display", "displays", "monitor", "resolution", "brightness", "sound", "volume", "audio", "microphone", "speaker",
    "speakers", "wallpaper", "background", "appearance", "theme", "dark", "accent", "font", "fonts", "keyboard", "shortcut", "shortcuts", "mouse", "trackpad", "touchpad", "cursor", "pointer", "battery",
    "power", "sleep", "notifications", "notification", "privacy", "password", "accounts", "account", "language", "region", "time", "date", "timezone", "update", "updates", "printer", "printers", "dock",
    "island", "menu", "bar", "night", "accessibility", "zoom", "lock", "face", "fingerprint", "users", "storage", "default", "defaults",
];

/// What only reads, as the assistant sees it (mod.rs `reads`): a search, a
/// page, the weather; the rest of voice's rules are commands
fn reads(a: &Action) -> bool {
    matches!(a, Action::WebSearch { .. } | Action::ReadPage { .. } | Action::Weather | Action::Calendar { .. } | Action::ReadClipboard)
}

fn is_settings_name(app: &str) -> bool {
    matches!(app.trim().to_lowercase().as_str(), "settings" | "system settings" | "tessera settings" | "preferences" | "system preferences")
}

/// voice_exec::resolve without a Host: an app's real name, or None when there's no such app
pub fn resolve(apps: &[Entry], a: &Action) -> Option<(Action, String)> {
    let named = |app: &str| -> Option<(String, String)> {
        if is_settings_name(app) {
            return Some(("Settings".into(), "preferences-system".into()));
        }
        find_app(apps, app).map(|e| (e.name.clone(), e.icon.clone()))
    };
    match a {
        Action::OpenApp { app } => named(app).map(|(n, i)| (Action::OpenApp { app: n }, i)),
        Action::SwitchApp { app } => named(app).map(|(n, i)| (Action::SwitchApp { app: n }, i)),
        Action::QuitApp { app } => named(app).map(|(n, i)| (Action::QuitApp { app: n }, i)),
        Action::CloseApp { app } if !app.is_empty() => named(app).map(|(n, i)| (Action::CloseApp { app: n }, i)),
        other => Some((other.clone(), String::new())),
    }
}

/// The words read as a question ("what's…", "how do I…", "…?")
pub fn is_question(q: &str) -> bool {
    let t = q.trim();
    t.ends_with('?') || normalize(t).first().is_some_and(|w| QUESTION_LEADS.contains(&w.as_str()))
}

/// Looks like a file's name or a path ("report.pdf", "~/Documents", "/etc")
fn looks_like_file(q: &str) -> bool {
    let t = q.trim();
    if t.starts_with('/') || t.starts_with("~/") {
        return true;
    }
    t.split_whitespace().any(|w| {
        let w = w.trim_end_matches(['?', '!', ',']);
        match w.rsplit_once('.') {
            Some((stem, ext)) => !stem.is_empty() && (2..=4).contains(&ext.len()) && ext.chars().all(|c| c.is_ascii_alphanumeric()) && ext.chars().any(|c| c.is_ascii_alphabetic()) && !w.contains("://"),
            None => false,
        }
    })
}

/// The words for the App Store ("install obs studio app" → "obs studio")
pub fn store_words(q: &str) -> String {
    let mut w: Vec<&str> = q.split_whitespace().collect();
    while w.first().is_some_and(|x| ["install", "get", "download", "uninstall", "find"].contains(&x.to_lowercase().as_str())) && w.len() > 1 {
        w.remove(0);
    }
    while w.last().is_some_and(|x| ["app", "apps", "application"].contains(&x.to_lowercase().as_str())) && w.len() > 1 {
        w.pop();
    }
    w.join(" ")
}

/// The "Search in apps" rows that make sense for these words, in order:
/// the web (the quick-look browser), Files, the App Store, Settings, the
/// sidebar's chat. A command voice's rules know ("set a timer…") gets none
/// but Settings when it's about one; a question gets the web and the
/// sidebar; a short name gets Files and, when no app here has it, the App
/// Store. `private`: asked from an app marked private (no sidebar: its
/// model may be a cloud one).
pub fn search_in_apps(q: &str, apps: &[Entry], private: bool, icons: &Icons) -> Vec<Row> {
    let t = q.trim();
    if t.chars().count() < 2 {
        return Vec::new();
    }
    let words = normalize(t);
    if words.is_empty() {
        return Vec::new();
    }
    let parsed = intent::parse(t);
    let command = parsed.as_ref().is_some_and(|a| !reads(a));
    let question = is_question(t);
    let has_any = |list: &[&str]| words.iter().any(|w| list.contains(&w.as_str()));
    let file_hint = looks_like_file(t) || has_any(FILE_WORDS);
    let store_hint = has_any(STORE_WORDS) && !question;
    let settings_hint = has_any(SETTINGS_WORDS) && words.len() <= 6;
    let installed = find_app(apps, t).is_some();
    let short = words.len() <= 3;
    let row = |id: &str, title: &str, icon: &str, glyph: &'static str| Row { id: id.into(), section: "apps", title: title.into(), subtitle: String::new(), icon: icon.into(), glyph, tessera: false };
    let mut out = Vec::new();
    if !command {
        out.push(row("web", "Search the web", "web-browser", "globe"));
    }
    if !command && !question && (file_hint || short) {
        out.push(row("files", "Search files", &icons.files, "folder"));
    }
    if !command && (store_hint || (short && !question && !installed && !file_hint)) {
        out.push(row("store", "Search App Store", "system-software-install", "storefront"));
    }
    if settings_hint {
        out.push(row("settings", "Search Settings", "preferences-system", "gear"));
    }
    if !command && !private {
        out.push(Row { id: "sidebar".into(), section: "apps", title: "Ask in sidebar".into(), subtitle: String::new(), icon: String::new(), glyph: "sidebar-simple", tessera: true });
    }
    out
}

/// Actions to offer while you type, before the words are a whole command:
/// (the words that run it, what they match). Each runs through voice's
/// rules when picked, so the phrase must parse.
const TEMPLATES: &[(&str, &[&str])] = &[
    ("Set a timer for 10 minutes", &["timer", "countdown"]),
    ("Turn on Do Not Disturb", &["disturb", "dnd", "focus", "quiet"]),
    ("Take a screenshot", &["screenshot", "capture"]),
    ("Take a screenshot of an area", &["screenshot", "area"]),
    ("Lock the screen", &["lock"]),
    ("Mute the sound", &["mute", "sound", "silence"]),
    ("Turn the volume up", &["volume", "louder"]),
    ("Turn the volume down", &["volume", "quieter"]),
    ("Turn the brightness up", &["brightness", "brighter"]),
    ("Turn the brightness down", &["brightness", "dimmer"]),
    ("Turn on dark mode", &["dark"]),
    ("Turn on light mode", &["light"]),
    ("Turn Wi-Fi on", &["wifi", "wireless"]),
    ("Turn Bluetooth on", &["bluetooth"]),
    ("Go to space 2", &["space", "workspace", "desktop"]),
];

/// Live suggestions for the words: the action they already are (voice's
/// rules), apps whose names start with them ("fir" → Open Firefox), then
/// actions they're the start of ("tim" → Set a timer for 10 minutes)
pub fn suggestions(q: &str, apps: &[Entry]) -> Vec<Row> {
    let t = q.trim();
    let mut out: Vec<Row> = Vec::new();
    if t.chars().count() < 2 {
        return out;
    }
    let push = |out: &mut Vec<Row>, r: Row| {
        if out.len() < MOST_SUGGEST && !out.iter().any(|x| x.title.eq_ignore_ascii_case(&r.title)) {
            out.push(r);
        }
    };
    let say = |words: &str, title: String, icon: String, glyph: &'static str| Row { id: format!("say:{words}"), section: "suggest", title, subtitle: String::new(), icon, glyph, tessera: false };
    // the words as a command (an app that isn't here: nothing)
    let parsed = intent::parse(t);
    if let Some(a) = parsed.as_ref().filter(|a| !reads(a)) {
        if let Some((a, icon)) = resolve(apps, a) {
            push(&mut out, say(t, intent::sentence(&intent::describe(&a)), icon, super::tools::icon(&super::tools::Tool::Act(a.clone()))));
        }
    }
    // apps by name ("fir", "open fir")
    let words = normalize(t);
    let lead = ["open", "launch", "start", "run", "switch", "to", "show", "focus"];
    let rest: Vec<&str> = words.iter().map(String::as_str).skip_while(|w| lead.contains(w)).collect();
    let name_q = rest.join(" ");
    if name_q.chars().count() >= 2 && rest.len() <= 3 {
        let mut found: Vec<(u8, &Entry)> = apps
            .iter()
            .filter(|e| !e.no_display && !e.name.is_empty())
            .filter_map(|e| {
                let n = normalize(&e.name).join(" ");
                let rank = if n == name_q {
                    0
                } else if n.starts_with(&name_q) {
                    1
                } else if normalize(&e.name).iter().any(|w| w.starts_with(&name_q)) {
                    2
                } else {
                    return None;
                };
                Some((rank, e))
            })
            .collect();
        found.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.name.len().cmp(&b.1.name.len())).then_with(|| a.1.name.cmp(&b.1.name)));
        for (_, e) in found.into_iter().take(3) {
            push(&mut out, say(&format!("open {}", e.name), format!("Open {}", e.name), e.icon.clone(), "app-window"));
        }
    }
    // the start of an action ("tim", "set a t", "dark")
    let joined = words.join(" ");
    let typed_kind = parsed.as_ref().map(std::mem::discriminant);
    for (phrase, keys) in TEMPLATES {
        let p = normalize(phrase).join(" ");
        let starts = joined.chars().count() >= 3 && p.starts_with(&joined) && p != joined;
        let keyed = words.iter().any(|w| w.chars().count() >= 3 && keys.iter().any(|k| k.starts_with(w.as_str())));
        if !(starts || keyed) {
            continue;
        }
        let Some(a) = intent::parse(phrase) else { continue };
        // (the words already make this kind of action: that one, not an example)
        if typed_kind.is_some() && typed_kind == Some(std::mem::discriminant(&a)) {
            continue;
        }
        push(&mut out, say(phrase, phrase.to_string(), String::new(), super::tools::icon(&super::tools::Tool::Act(a.clone()))));
    }
    out
}

/// Everything the panel offers for the words
pub fn build(q: &str, apps: &[Entry], private: bool, icons: &Icons) -> Vec<Row> {
    let mut rows = suggestions(q, apps);
    rows.extend(search_in_apps(q, apps, private, icons));
    rows
}

#[cfg(test)]
mod tests {
    use super::*;

    fn app(id: &str, name: &str, icon: &str) -> Entry {
        Entry { id: id.into(), name: name.into(), icon: icon.into(), ..Default::default() }
    }

    fn apps() -> Vec<Entry> {
        vec![app("firefox", "Firefox", "firefox"), app("org.kde.dolphin", "Dolphin", "system-file-manager"), app("org.gnome.Fractal", "Fractal", "fractal"), app("obsidian", "Obsidian", "obsidian")]
    }

    fn ids(r: &[Row]) -> Vec<String> {
        r.iter().map(|r| r.id.clone()).collect()
    }

    #[test]
    fn a_question_searches_the_web_and_asks_the_sidebar() {
        let r = search_in_apps("what's the tallest mountain in europe?", &apps(), false, &Icons::default());
        assert_eq!(ids(&r), ["web", "sidebar"]);
        assert_eq!(r[0].title, "Search the web");
        assert!(r[1].tessera);
    }

    #[test]
    fn a_short_name_searches_files_and_the_store() {
        let r = search_in_apps("blender", &apps(), false, &Icons::default());
        assert_eq!(ids(&r), ["web", "files", "store", "sidebar"]);
        // (an app that's here: no App Store)
        let r = search_in_apps("firefox", &apps(), false, &Icons::default());
        assert_eq!(ids(&r), ["web", "files", "sidebar"]);
    }

    #[test]
    fn a_file_name_searches_files_not_the_store() {
        let r = search_in_apps("tax return 2025 pdf", &apps(), false, &Icons { files: "org.kde.dolphin".into() });
        assert!(ids(&r).contains(&"files".to_string()));
        assert!(!ids(&r).contains(&"store".to_string()));
        assert_eq!(r.iter().find(|r| r.id == "files").unwrap().icon, "org.kde.dolphin");
        assert!(ids(&search_in_apps("notes.txt", &apps(), false, &Icons::default())).contains(&"files".to_string()));
        assert!(looks_like_file("~/Downloads"));
        assert!(!looks_like_file("version 2.5"));
        assert!(!looks_like_file("https://example.org"));
    }

    #[test]
    fn installing_searches_the_store() {
        let r = search_in_apps("install obs studio", &apps(), false, &Icons::default());
        assert!(ids(&r).contains(&"store".to_string()));
        assert_eq!(store_words("install obs studio app"), "obs studio");
        assert_eq!(store_words("app"), "app");
    }

    #[test]
    fn settings_words_search_settings() {
        let r = search_in_apps("bluetooth headphones", &apps(), false, &Icons::default());
        assert!(ids(&r).contains(&"settings".to_string()));
        // (a command: only Settings, when it's about one)
        let r = search_in_apps("turn off wifi", &apps(), false, &Icons::default());
        assert_eq!(ids(&r), ["settings"]);
        let r = search_in_apps("set a timer for 10 minutes", &apps(), false, &Icons::default());
        assert!(r.is_empty());
    }

    #[test]
    fn private_leaves_out_the_sidebar() {
        let r = search_in_apps("why is the sky blue", &apps(), true, &Icons::default());
        assert_eq!(ids(&r), ["web"]);
    }

    #[test]
    fn too_little_to_search() {
        assert!(search_in_apps("", &apps(), false, &Icons::default()).is_empty());
        assert!(search_in_apps("a", &apps(), false, &Icons::default()).is_empty());
        assert!(suggestions("f", &apps()).is_empty());
    }

    #[test]
    fn apps_by_the_start_of_their_names() {
        let r = suggestions("fir", &apps());
        assert_eq!(r[0].title, "Open Firefox");
        assert_eq!(r[0].id, "say:open Firefox");
        assert_eq!(r[0].icon, "firefox");
        let r = suggestions("open f", &apps());
        assert!(r.is_empty() || r.iter().all(|r| r.section == "suggest"));
        let r = suggestions("open fra", &apps());
        assert!(r.iter().any(|r| r.title == "Open Fractal"));
    }

    #[test]
    fn a_whole_command_is_offered_as_it_will_run() {
        let r = suggestions("set a timer for 10 minutes", &apps());
        assert_eq!(r[0].title, "Start a timer for 10 minutes");
        assert_eq!(r[0].id, "say:set a timer for 10 minutes");
        // (not the example of the same kind again)
        assert!(!r.iter().any(|r| r.title == "Set a timer for 10 minutes"));
        let r = suggestions("open firefox", &apps());
        assert_eq!(r[0].title, "Open Firefox");
        // (an app that isn't here: not offered)
        assert!(!suggestions("open blender", &apps()).iter().any(|r| r.title.contains("lender")));
    }

    #[test]
    fn the_start_of_an_action() {
        let r = suggestions("tim", &apps());
        assert!(r.iter().any(|r| r.title == "Set a timer for 10 minutes" && r.id == "say:Set a timer for 10 minutes"));
        let r = suggestions("set a t", &apps());
        assert!(r.iter().any(|r| r.title == "Set a timer for 10 minutes"));
        let r = suggestions("screensh", &apps());
        assert!(r.iter().any(|r| r.title == "Take a screenshot"));
        // (every example is a command voice's rules know)
        for (p, _) in TEMPLATES {
            assert!(intent::parse(p).is_some(), "{p}");
        }
        assert!(suggestions("hello there", &apps()).is_empty());
    }

    #[test]
    fn at_most_a_few() {
        let many: Vec<Entry> = (0..10).map(|i| app(&format!("t{i}"), &format!("Term{i}"), "")).collect();
        assert!(suggestions("term", &many).len() <= MOST_SUGGEST);
    }

    #[test]
    fn the_panel_offers_suggestions_first() {
        let r = build("fir", &apps(), false, &Icons::default());
        assert_eq!(r[0].section, "suggest");
        assert!(r.iter().any(|r| r.section == "apps"));
        assert_eq!(r[0].to_json()["id"], "say:open Firefox");
    }
}
