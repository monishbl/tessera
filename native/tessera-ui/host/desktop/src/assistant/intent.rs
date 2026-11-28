//! The fast path (28 Nov evening): common commands understood at once,
//! without waiting for the model (it takes 3–9 s a turn on the laptop's CPU,
//! and "Open YouTube on Zen browser" got no tool call at all from it).
//!
//!   parse(text, has_app)  a `Tool` for the words, or None (the model's turn)
//!
//! It knows: open an app; open a site or link, in a named browser ("Open
//! YouTube on Zen browser" → youtube.com in Zen); volume and brightness to a
//! level or up and down; mute; play, pause, next, previous; Wi-Fi and
//! Bluetooth on and off; Focus (Do Not Disturb) on and off; dark and light
//! mode; switch to an app or to space N; move the window to space N; tile
//! the window, full screen; timers; "what's on my screen". Mishearings of
//! speech recognition are put right first (`fix`): "Awesome, my screen",
//! "turn of the wifey", "you tube", "fire fox", "dark mood", "space to"…
//! Voice commands' own rules (screen/voice_intent.rs) do the rest of the
//! settings; anything unsure goes to the model, with tools.
//!
//! Apps by name are found fuzzily later (`find_app`: "Zen browser" →
//! zen.desktop, "fire fox" → Firefox); `find_browser` finds a browser.

use super::tools::{site_url, Tool};
use crate::screen::voice_intent::{self as vi, Action};
use tessera_core::services::apps::Entry;

/// Sites known by name: (words, link, shown name)
const SITES: &[(&str, &str, &str)] = &[
    ("youtube", "https://www.youtube.com", "YouTube"),
    ("youtube music", "https://music.youtube.com", "YouTube Music"),
    ("google", "https://www.google.com", "Google"),
    ("gmail", "https://mail.google.com", "Gmail"),
    ("google mail", "https://mail.google.com", "Gmail"),
    ("google drive", "https://drive.google.com", "Google Drive"),
    ("google docs", "https://docs.google.com", "Google Docs"),
    ("google maps", "https://maps.google.com", "Google Maps"),
    ("google calendar", "https://calendar.google.com", "Google Calendar"),
    ("google photos", "https://photos.google.com", "Google Photos"),
    ("github", "https://github.com", "GitHub"),
    ("gitlab", "https://gitlab.com", "GitLab"),
    ("reddit", "https://www.reddit.com", "Reddit"),
    ("twitter", "https://x.com", "X"),
    ("x", "https://x.com", "X"),
    ("facebook", "https://www.facebook.com", "Facebook"),
    ("instagram", "https://www.instagram.com", "Instagram"),
    ("linkedin", "https://www.linkedin.com", "LinkedIn"),
    ("netflix", "https://www.netflix.com", "Netflix"),
    ("prime video", "https://www.primevideo.com", "Prime Video"),
    ("amazon", "https://www.amazon.com", "Amazon"),
    ("wikipedia", "https://www.wikipedia.org", "Wikipedia"),
    ("chatgpt", "https://chatgpt.com", "ChatGPT"),
    ("claude", "https://claude.ai", "Claude"),
    ("whatsapp", "https://web.whatsapp.com", "WhatsApp"),
    ("whatsapp web", "https://web.whatsapp.com", "WhatsApp"),
    ("hacker news", "https://news.ycombinator.com", "Hacker News"),
    ("stack overflow", "https://stackoverflow.com", "Stack Overflow"),
    ("stackoverflow", "https://stackoverflow.com", "Stack Overflow"),
    ("twitch", "https://www.twitch.tv", "Twitch"),
    ("spotify web", "https://open.spotify.com", "Spotify"),
    ("outlook", "https://outlook.live.com", "Outlook"),
    ("bing", "https://www.bing.com", "Bing"),
    ("duckduckgo", "https://duckduckgo.com", "DuckDuckGo"),
    ("maps", "https://maps.google.com", "Google Maps"),
    ("news", "https://news.google.com", "Google News"),
    ("arch wiki", "https://wiki.archlinux.org", "ArchWiki"),
];

/// A site's link by its name ("youtube" → https://www.youtube.com)
pub fn known_site(words: &str) -> Option<&'static str> {
    let w = words.trim().to_lowercase();
    let w = w.strip_suffix(".com").unwrap_or(&w);
    SITES.iter().find(|s| s.0 == w).map(|s| s.1)
}

/// A known site's shown name by its host ("youtube.com" → "YouTube")
pub fn site_title(host: &str) -> Option<&'static str> {
    let h = host.trim().to_lowercase();
    let h = h.strip_prefix("www.").unwrap_or(&h);
    SITES.iter().find(|s| s.1.trim_start_matches("https://").trim_start_matches("www.") == h).map(|s| s.2)
}

/// Words that name a browser (an app's id, name or generic name has one)
const BROWSERS: &[&str] = &["zen", "firefox", "chrome", "chromium", "brave", "vivaldi", "edge", "librewolf", "floorp", "waterfox", "opera", "epiphany", "qutebrowser", "falkon", "midori", "tor browser", "mullvad browser", "web browser"];

/// The words as heard, put right: what speech recognition often gets wrong
/// for these commands (lower case, one space between words)
pub fn fix(text: &str) -> String {
    // (keep what a link needs: . / : - ? = & %)
    let mut s = String::with_capacity(text.len());
    for c in text.to_lowercase().chars() {
        if c.is_alphanumeric() || " ./:-?=&%'_#+".contains(c) {
            s.push(c);
        } else {
            s.push(' ');
        }
    }
    let mut w: Vec<String> = s.split_whitespace().map(|x| x.trim_matches(['.', '?', '\'', '-']).to_string()).filter(|x| !x.is_empty()).collect();
    // (whole phrases first)
    const PHRASES: &[(&[&str], &[&str])] = &[
        (&["awesome", "my", "screen"], &["what's", "on", "my", "screen"]),
        (&["awesome", "the", "screen"], &["what's", "on", "the", "screen"]),
        (&["what", "some", "my", "screen"], &["what's", "on", "my", "screen"]),
        (&["what's", "own", "my", "screen"], &["what's", "on", "my", "screen"]),
        (&["watts", "on", "my", "screen"], &["what's", "on", "my", "screen"]),
        (&["what's", "on", "my", "scream"], &["what's", "on", "my", "screen"]),
        (&["you", "tube"], &["youtube"]),
        (&["u", "tube"], &["youtube"]),
        (&["fire", "fox"], &["firefox"]),
        (&["why", "fi"], &["wifi"]),
        (&["wi", "fi"], &["wifi"]),
        (&["wai", "fi"], &["wifi"]),
        (&["y", "fi"], &["wifi"]),
        (&["blue", "tooth"], &["bluetooth"]),
        (&["full", "screen"], &["fullscreen"]),
        (&["dark", "mood"], &["dark", "mode"]),
        (&["light", "mood"], &["light", "mode"]),
        (&["do", "not", "disturbed"], &["do", "not", "disturb"]),
        (&["set", "a", "time", "for"], &["set", "a", "timer", "for"]),
        (&["next", "son"], &["next", "song"]),
        (&["git", "hub"], &["github"]),
        (&["chat", "gpt"], &["chatgpt"]),
        (&["what", "is", "on"], &["what's", "on"]),
        (&["whats", "on"], &["what's", "on"]),
    ];
    let mut i = 0;
    while i < w.len() {
        let mut hit = false;
        for (from, to) in PHRASES {
            if w.len() - i >= from.len() && w[i..i + from.len()].iter().zip(from.iter()).all(|(a, b)| a == b) {
                w.splice(i..i + from.len(), to.iter().map(|x| x.to_string()));
                i += to.len();
                hit = true;
                break;
            }
        }
        if !hit {
            i += 1;
        }
    }
    // (single words)
    for x in w.iter_mut() {
        let to = match x.as_str() {
            "wifey" | "wi-fi" | "wify" | "wiffy" => "wifi",
            "youtub" | "utube" | "youtube's" => "youtube",
            "crome" | "chrom" => "chrome",
            "volumn" | "volum" | "valium" => "volume",
            "britness" | "brightnes" => "brightness",
            "fullscreen" => "fullscreen",
            "screne" => "screen",
            _ => continue,
        };
        *x = to.to_string();
    }
    // ("turn of the wifi": off)
    for k in 0..w.len() {
        if w[k] == "of" {
            let after_turn = k > 0 && ["turn", "switch", "turned"].contains(&w[k - 1].as_str());
            let last = k + 1 == w.len() && k > 0;
            if after_turn || last {
                w[k] = "off".into();
            }
        }
    }
    // ("space to": 2, "space for": 4, "space won": 1)
    for k in 1..w.len() {
        if ["space", "workspace", "desktop"].contains(&w[k - 1].as_str()) {
            let n = match w[k].as_str() {
                "to" | "too" | "two" => "2",
                "for" | "four" => "4",
                "won" | "one" => "1",
                "tree" | "three" => "3",
                "ate" | "eight" => "8",
                _ => continue,
            };
            // ("go to space to": the last word, or before "please")
            if k + 1 == w.len() || w[k + 1] == "please" {
                w[k] = n.into();
            }
        }
    }
    w.join(" ")
}

fn starts<'a>(w: &'a [&'a str], lead: &[&str]) -> Option<&'a [&'a str]> {
    (w.len() >= lead.len() && w.iter().zip(lead).all(|(a, b)| a == b)).then(|| &w[lead.len()..])
}

/// Politeness around a command ("hey tessera, could you please … for me")
fn trim_polite<'a>(mut w: &'a [&'a str]) -> &'a [&'a str] {
    const LEADS: &[&[&str]] = &[
        &["hey", "tessera"], &["ok", "tessera"], &["okay", "tessera"], &["tessera"], &["please"], &["can", "you"], &["could", "you"], &["would", "you"], &["will", "you"], &["i", "want", "to"],
        &["i'd", "like", "to"], &["i", "want", "you", "to"], &["go", "ahead", "and"], &["just"], &["ok"], &["okay"], &["hey"], &["um"], &["uh"], &["so"], &["now"],
    ];
    const TAILS: &[&[&str]] = &[&["please"], &["for", "me"], &["now"], &["right", "now"], &["thanks"], &["thank", "you"]];
    loop {
        let before = w.len();
        for l in LEADS {
            if let Some(r) = starts(w, l).filter(|r| !r.is_empty()) {
                w = r;
            }
        }
        for t in TAILS {
            if w.len() > t.len() && w[w.len() - t.len()..] == **t {
                w = &w[..w.len() - t.len()];
            }
        }
        if w.len() == before {
            return w;
        }
    }
}

/// "what's on my screen", "describe this window", "what am I looking at"
fn is_look(s: &str) -> Option<bool> {
    let window = s.contains("window") || s.contains("this app");
    let about = ["what's on", "what is on", "what's in", "describe", "look at", "what do you see", "can you see", "read my screen", "read the screen", "explain what's on", "summarize my screen", "summarise my screen", "what's this on"];
    let screenish = s.contains("screen") || s.contains("window") || s.contains("this app");
    if (screenish && about.iter().any(|a| s.contains(a))) || s.contains("what am i looking at") || s == "look at this" || s == "what's this" {
        return Some(window && !s.contains("screen"));
    }
    None
}

/// play / pause / next / previous, when that's all that was said
fn media(w: &[&str]) -> Option<&'static str> {
    // (only these words: "play some jazz" is the model's, what to play)
    const WORDS: &[&str] = &[
        "play", "resume", "unpause", "continue", "pause", "paws", "stop", "next", "skip", "previous", "last", "the", "music", "song", "track", "video", "it", "this", "that", "to", "a", "media",
        "playback", "one", "podcast", "player", "playing", "again", "my",
    ];
    let first = *w.first()?;
    if !w.iter().all(|x| WORDS.contains(x)) {
        return None;
    }
    let has = |x: &str| w.contains(&x);
    let about = w.iter().any(|x| ["music", "song", "track", "video", "playback", "podcast", "media", "playing"].contains(x));
    if has("next") || first == "skip" {
        Some("next")
    } else if has("previous") || (has("last") && about) {
        Some("previous")
    } else if first == "pause" || first == "paws" || (first == "stop" && about) {
        Some("pause")
    } else if ["play", "resume", "unpause"].contains(&first) || (first == "continue" && about) {
        Some("play")
    } else {
        None
    }
}

/// "tile this window to the left", "snap it right", "make it full screen", "maximize this"
fn tile(w: &[&str]) -> Option<&'static str> {
    let has = |x: &str| w.contains(&x);
    if w.iter().any(|x| ["space", "workspace", "desktop", "monitor", "display"].contains(x)) {
        return None;
    }
    if has("fullscreen") && w.len() <= 7 {
        return Some("fullscreen");
    }
    let verb = ["tile", "snap", "put", "move", "dock", "push", "send", "maximize", "maximise", "center", "centre", "make"].contains(&w.first().copied().unwrap_or(""));
    if !verb || w.len() > 8 {
        return None;
    }
    let target = w.iter().any(|x| ["window", "this", "it", "that", "app"].contains(x)) || w.len() <= 3;
    if !target {
        return None;
    }
    if ["maximize", "maximise"].contains(&w[0]) || has("maximized") || has("bigger") {
        return Some("fill");
    }
    if ["center", "centre"].contains(&w[0]) || has("center") || has("centre") || has("middle") {
        return Some("center");
    }
    for side in ["left", "right", "top", "bottom"] {
        if has(side) {
            return Some(match side {
                "left" => "left",
                "right" => "right",
                "top" => "top",
                _ => "bottom",
            });
        }
    }
    None
}

/// Where a link should open: "on zen", "in the zen browser", "with firefox", "using chrome"
fn split_browser<'a>(w: &'a [&'a str], has_app: &dyn Fn(&str) -> bool) -> (&'a [&'a str], String) {
    for k in (1..w.len()).rev() {
        if !["on", "in", "with", "using", "through"].contains(&w[k]) {
            continue;
        }
        let mut tail: Vec<&str> = w[k + 1..].to_vec();
        while tail.first().is_some_and(|x| ["the", "my", "a"].contains(x)) {
            tail.remove(0);
        }
        if tail.is_empty() || tail.len() > 3 {
            continue;
        }
        let name = tail.join(" ");
        let bare = name.strip_suffix(" browser").unwrap_or(&name).to_string();
        let named_browser = BROWSERS.iter().any(|b| bare == *b || name == *b) || name.ends_with("browser");
        if named_browser || (has_app(&name) && tail.len() <= 2 && w[..k].len() >= 1 && site_url(&w[..k].join(" ")).is_some() && known_site(&w[..k].join(" ")).is_some()) {
            return (&w[..k], if name == "browser" || name == "web browser" || name == "the browser" || name == "default browser" { String::new() } else { name });
        }
    }
    (w, String::new())
}

/// A site's words that make an "open": a link, a domain, a known site
fn site_of(words: &[&str], has_app: &dyn Fn(&str) -> bool, browser_named: bool) -> Option<String> {
    let s = words.join(" ");
    let s = s.trim();
    if s.is_empty() {
        return None;
    }
    let looks_like_link = s.starts_with("http://") || s.starts_with("https://") || (!s.contains(' ') && s.contains('.') && site_url(s).is_some_and(|u| !u.ends_with(".com") || s.ends_with(".com")));
    let mut w: Vec<&str> = words.to_vec();
    while w.first().is_some_and(|x| ["the", "a", "my"].contains(x)) {
        w.remove(0);
    }
    while w.last().is_some_and(|x| ["website", "site", "page", "homepage", "web", "dot", "com"].contains(x)) {
        w.pop();
    }
    let name = w.join(" ");
    if looks_like_link {
        return site_url(s);
    }
    if known_site(&name).is_some() && (browser_named || !has_app(&name)) {
        return site_url(&name);
    }
    // ("open reddit in zen": a single word, a browser named)
    if browser_named && w.len() == 1 && !has_app(&name) {
        return site_url(&name);
    }
    None
}

/// A `Tool` for these words, or None (the model's). `has_app`: whether an
/// app by that name is installed (so "open spotify" opens the app, not the site)
pub fn parse(text: &str, has_app: &dyn Fn(&str) -> bool) -> Option<Tool> {
    let fixed = fix(text);
    let all: Vec<&str> = fixed.split(' ').filter(|x| !x.is_empty()).collect();
    let w = trim_polite(&all);
    if w.is_empty() || w.len() > 14 {
        return None;
    }
    let s = w.join(" ");

    // What's on the screen
    if let Some(window) = is_look(&s) {
        return Some(Tool::Look { question: text.trim().to_string(), window });
    }
    // Media
    if let Some(cmd) = media(w) {
        return Some(Tool::Media { cmd: cmd.into() });
    }
    // Opening: a link or a site, maybe in a named browser; else an app (voice's rules, below)
    for lead in [&["open", "up"][..], &["open"], &["go", "to"], &["visit"], &["launch"], &["browse", "to"], &["navigate", "to"], &["take", "me", "to"], &["pull", "up"], &["bring", "up"], &["load"], &["show", "me"], &["start"]] {
        let Some(rest) = starts(w, lead) else { continue };
        if rest.is_empty() {
            continue;
        }
        // ("go to space 2" is voice's)
        if rest.iter().any(|x| ["space", "workspace", "desktop"].contains(x)) {
            break;
        }
        let (target, browser) = split_browser(rest, has_app);
        if let Some(url) = site_of(target, has_app, !browser.is_empty()) {
            return Some(Tool::WebOpen { url, browser });
        }
        // ("open zen browser" / "open the files app": an app, below)
        break;
    }
    // Typing and keys: "type hello world (and press enter)", "press ctrl t"
    if w[0] == "type" && w.len() > 1 && !["of", "in", "is", "a"].contains(&w[1]) {
        if let Some(t) = typed(text) {
            return Some(t);
        }
    }
    if w[0] == "press" && w.len() > 1 {
        let keys = w[1..].join(" ");
        if super::act::combos(&keys).is_ok() {
            return Some(Tool::Keys { keys });
        }
    }
    // Tiling, full screen
    if let Some(to) = tile(w) {
        return Some(Tool::Tile { to: to.into() });
    }
    // Focus: "focus on", "turn on focus", "focus mode off" (not "focus firefox": that switches to it)
    if w.contains(&"focus") {
        let on = w.iter().any(|x| ["on", "enable", "start", "activate"].contains(x));
        let off = w.iter().any(|x| ["off", "disable", "stop", "end", "deactivate"].contains(x));
        let mode = w.contains(&"mode") || w.first().is_some_and(|x| ["turn", "switch", "enable", "disable", "start", "stop", "end"].contains(x)) || w.len() <= 2;
        if mode && on != off {
            return Some(Tool::Act(Action::Dnd { on, minutes: 0 }));
        }
    }
    // Voice's rules: volume, brightness, mute, Wi-Fi, Bluetooth, DND, dark mode,
    // spaces, timers, apps (searches and reads go to the model: it says what it found)
    let a = vi::parse(&s)?;
    match a {
        Action::WebSearch { .. } | Action::ReadPage { .. } | Action::Weather | Action::Calendar { .. } | Action::ReadClipboard | Action::Screenshot { .. } => None,
        // ("open the door" isn't an app: only names that are installed)
        Action::OpenApp { ref app } | Action::SwitchApp { ref app } if !has_app(app) => None,
        Action::QuitApp { ref app } | Action::CloseApp { ref app } if !app.is_empty() && !has_app(app) => None,
        Action::SwitchApp { app } => Some(Tool::Act(Action::OpenApp { app })),
        other => Some(Tool::Act(other)),
    }
}

/// "Type Hello World and press enter" → the words as written (their case
/// kept, quotes off), Enter after them when asked
fn typed(text: &str) -> Option<Tool> {
    let t = text.trim();
    // (the first "type " as a word, any case; byte offsets of the text itself)
    let i = t.char_indices().map(|(i, _)| i).find(|&i| t.get(i..i + 5).is_some_and(|s| s.eq_ignore_ascii_case("type ")) && (i == 0 || !t[..i].ends_with(char::is_alphanumeric)))?;
    let mut rest = t[i + 5..].trim().to_string();
    let mut enter = false;
    for tail in [" and press enter", " then press enter", " and hit enter", " and press return", ", then enter", " and enter"] {
        let r = rest.trim_end_matches('.');
        let n = tail.len();
        if r.len() > n && r.is_char_boundary(r.len() - n) && r[r.len() - n..].eq_ignore_ascii_case(tail) {
            rest = r[..r.len() - n].trim_end().trim_end_matches(',').to_string();
            enter = true;
            break;
        }
    }
    let rest = rest.trim().trim_matches(['"', '“', '”', '\'']).trim().to_string();
    (!rest.is_empty() && rest.chars().count() <= 2000).then_some(Tool::Type { text: rest, enter })
}

/// Edit distance (short names only)
fn lev(a: &str, b: &str) -> usize {
    let a: Vec<char> = a.chars().collect();
    let b: Vec<char> = b.chars().collect();
    let mut prev: Vec<usize> = (0..=b.len()).collect();
    for i in 1..=a.len() {
        let mut cur = vec![i; b.len() + 1];
        for j in 1..=b.len() {
            cur[j] = (prev[j] + 1).min(cur[j - 1] + 1).min(prev[j - 1] + usize::from(a[i - 1] != b[j - 1]));
        }
        prev = cur;
    }
    prev[b.len()]
}

/// An app by its name as said, fuzzily: voice's rules (the name, the id, a
/// start, a word, the generic name), then without "browser"/"app" at the
/// end ("Zen browser" → zen.desktop), then a near spelling ("fire fox",
/// "chrom"), then the words squashed together ("visual studio code" → code)
pub fn find_app<'a>(entries: &'a [Entry], said: &str) -> Option<&'a Entry> {
    let said = fix(said);
    if let Some(e) = vi::find_app(entries, &said) {
        return Some(e);
    }
    let mut w: Vec<&str> = said.split(' ').filter(|x| !x.is_empty()).collect();
    while w.len() > 1 && ["the", "my", "a", "an"].contains(&w[0]) {
        w.remove(0);
        if let Some(e) = vi::find_app(entries, &w.join(" ")) {
            return Some(e);
        }
    }
    while w.last().is_some_and(|x| ["browser", "app", "application", "program", "web"].contains(x)) && w.len() > 1 {
        w.pop();
        if let Some(e) = vi::find_app(entries, &w.join(" ")) {
            return Some(e);
        }
    }
    let q: String = w.join("");
    if q.chars().count() < 4 {
        return None;
    }
    let shown: Vec<&Entry> = entries.iter().filter(|e| !e.no_display).collect();
    let squash = |s: &str| s.to_lowercase().chars().filter(|c| c.is_alphanumeric()).collect::<String>();
    let close = |name: &str| {
        let n = squash(name);
        let most = if n.chars().count() >= 7 { 2 } else { 1 };
        !n.is_empty() && lev(&n, &q) <= most
    };
    shown
        .iter()
        .find(|e| close(&e.name) || close(e.id.rsplit('.').next().unwrap_or(&e.id)))
        .or_else(|| shown.iter().find(|e| squash(&e.name).starts_with(&q) && q.chars().count() >= 4))
        .copied()
}

/// Whether an entry is a web browser (its id, name or generic name says so)
pub fn is_browser(e: &Entry) -> bool {
    let id = e.id.to_lowercase();
    let name = e.name.to_lowercase();
    let generic = e.generic_name.to_lowercase();
    generic.contains("web browser") || BROWSERS.iter().any(|b| id.split(['.', '-', '_']).any(|p| p == *b) || name.split(' ').any(|p| p == *b))
}

/// A browser by its name as said ("zen", "the zen browser", "chrome")
pub fn find_browser<'a>(entries: &'a [Entry], said: &str) -> Option<&'a Entry> {
    let browsers: Vec<Entry> = entries.iter().filter(|e| is_browser(e)).cloned().collect();
    let found = find_app(&browsers, said)?;
    entries.iter().find(|e| e.id == found.id)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(id: &str, name: &str, generic: &str) -> Entry {
        Entry { id: id.into(), name: name.into(), generic_name: generic.into(), exec: id.into(), ..Default::default() }
    }

    fn apps() -> Vec<Entry> {
        vec![
            entry("zen", "Zen Browser", "Web Browser"),
            entry("org.gnome.Zenity", "Zenity", ""),
            entry("firefox", "Firefox", "Web Browser"),
            entry("org.kde.dolphin", "Files", "File Manager"),
            entry("kitty", "kitty", "Terminal emulator"),
            entry("spotify", "Spotify", "Music Player"),
            entry("code", "Visual Studio Code", "Text Editor"),
            entry("org.gnome.Calculator", "Calculator", ""),
        ]
    }

    fn has(name: &str) -> bool {
        find_app(&apps(), name).is_some()
    }

    fn p(t: &str) -> Option<Tool> {
        parse(t, &has)
    }

    fn web(url: &str, browser: &str) -> Option<Tool> {
        Some(Tool::WebOpen { url: url.into(), browser: browser.into() })
    }

    #[test]
    fn sites_in_named_browsers() {
        // (the user's own: no tool call came from the model, 28 Nov)
        assert_eq!(p("Open YouTube on Zen browser."), web("https://www.youtube.com", "zen browser"));
        assert_eq!(p("open youtube in zen"), web("https://www.youtube.com", "zen"));
        assert_eq!(p("Open you tube on the Zen browser please"), web("https://www.youtube.com", "zen browser"));
        assert_eq!(p("open gmail with firefox"), web("https://mail.google.com", "firefox"));
        assert_eq!(p("go to github.com in chrome"), web("https://github.com", "chrome"));
        assert_eq!(p("open https://example.com/a?b=1"), web("https://example.com/a?b=1", ""));
        assert_eq!(p("Open reddit in Firefox"), web("https://www.reddit.com", "firefox"));
        assert_eq!(p("open news.ycombinator.com"), web("https://news.ycombinator.com", ""));
        assert_eq!(p("take me to youtube"), web("https://www.youtube.com", ""));
        assert_eq!(p("Hey Tessera, could you open the YouTube website"), web("https://www.youtube.com", ""));
        // (an installed app by that name wins without a browser named)
        assert_eq!(p("open spotify"), Some(Tool::Act(Action::OpenApp { app: "spotify".into() })));
        // (a single unknown word only as a site when a browser is named)
        assert_eq!(p("open lwn in firefox"), web("https://lwn.com", "firefox"));
        assert_eq!(p("open lwn"), None);
    }

    #[test]
    fn apps_fuzzily() {
        assert_eq!(p("Open Firefox"), Some(Tool::Act(Action::OpenApp { app: "firefox".into() })));
        assert_eq!(p("open fire fox"), Some(Tool::Act(Action::OpenApp { app: "firefox".into() })));
        assert_eq!(p("launch the files app"), Some(Tool::Act(Action::OpenApp { app: "files".into() })));
        assert_eq!(p("switch to kitty"), Some(Tool::Act(Action::OpenApp { app: "kitty".into() })));
        assert_eq!(p("open zen browser"), Some(Tool::Act(Action::OpenApp { app: "zen browser".into() })));
        // (not an app here: the model's)
        assert_eq!(p("open the door"), None);
        assert_eq!(p("open my thesis"), None);
        let a = apps();
        assert_eq!(find_app(&a, "Zen browser").map(|e| e.id.as_str()), Some("zen"));
        assert_eq!(find_app(&a, "zen").map(|e| e.id.as_str()), Some("zen"));
        assert_eq!(find_app(&a, "fire fox").map(|e| e.id.as_str()), Some("firefox"));
        assert_eq!(find_app(&a, "firefx").map(|e| e.id.as_str()), Some("firefox"));
        assert_eq!(find_app(&a, "calculater").map(|e| e.id.as_str()), Some("org.gnome.Calculator"));
        assert_eq!(find_app(&a, "visual studio").map(|e| e.id.as_str()), Some("code"));
        assert_eq!(find_app(&a, "xyz"), None);
        assert_eq!(find_browser(&a, "zen").map(|e| e.id.as_str()), Some("zen"));
        assert_eq!(find_browser(&a, "the zen browser").map(|e| e.id.as_str()), Some("zen"));
        assert_eq!(find_browser(&a, "files"), None);
        assert!(is_browser(&a[0]) && is_browser(&a[2]) && !is_browser(&a[1]) && !is_browser(&a[3]));
    }

    #[test]
    fn settings_at_once() {
        assert_eq!(p("volume to 40"), Some(Tool::Act(Action::Volume { level: 40 })));
        assert_eq!(p("set the volume to forty percent"), Some(Tool::Act(Action::Volume { level: 40 })));
        assert_eq!(p("turn the volume up"), Some(Tool::Act(Action::VolumeStep { up: true })));
        assert_eq!(p("louder please"), Some(Tool::Act(Action::VolumeStep { up: true })));
        assert_eq!(p("brightness 70"), Some(Tool::Act(Action::Brightness { level: 70 })));
        assert_eq!(p("make the screen brighter"), Some(Tool::Act(Action::BrightnessStep { up: true })));
        assert_eq!(p("mute"), Some(Tool::Act(Action::Mute { on: true })));
        assert_eq!(p("turn off wifi"), Some(Tool::Act(Action::Wifi { on: false })));
        assert_eq!(p("Turn on Bluetooth."), Some(Tool::Act(Action::Bluetooth { on: true })));
        assert_eq!(p("turn on do not disturb"), Some(Tool::Act(Action::Dnd { on: true, minutes: 0 })));
        assert_eq!(p("focus on"), Some(Tool::Act(Action::Dnd { on: true, minutes: 0 })));
        assert_eq!(p("turn off focus mode"), Some(Tool::Act(Action::Dnd { on: false, minutes: 0 })));
        assert_eq!(p("dark mode"), Some(Tool::Act(Action::Appearance { dark: true })));
        assert_eq!(p("switch to light mode"), Some(Tool::Act(Action::Appearance { dark: false })));
        assert_eq!(p("go to space 3"), Some(Tool::Act(Action::GoSpace { n: 3 })));
        assert_eq!(p("switch to space two"), Some(Tool::Act(Action::GoSpace { n: 2 })));
        assert_eq!(p("move this window to space 4"), Some(Tool::Act(Action::MoveWindow { n: 4 })));
        assert_eq!(p("set a timer for 10 minutes"), Some(Tool::Act(Action::Timer { secs: 600, label: String::new() })));
        assert_eq!(p("pasta timer 5 min"), Some(Tool::Act(Action::Timer { secs: 300, label: "pasta".into() })));
    }

    #[test]
    fn media_windows_and_the_screen() {
        assert_eq!(p("pause"), Some(Tool::Media { cmd: "pause".into() }));
        assert_eq!(p("Pause the music"), Some(Tool::Media { cmd: "pause".into() }));
        assert_eq!(p("play"), Some(Tool::Media { cmd: "play".into() }));
        assert_eq!(p("resume the video"), Some(Tool::Media { cmd: "play".into() }));
        assert_eq!(p("next song"), Some(Tool::Media { cmd: "next".into() }));
        assert_eq!(p("Skip to the next song"), Some(Tool::Media { cmd: "next".into() }));
        assert_eq!(p("play the next track"), Some(Tool::Media { cmd: "next".into() }));
        assert_eq!(p("previous track"), Some(Tool::Media { cmd: "previous".into() }));
        // ("play X" is the model's: what to play)
        assert_eq!(p("play some jazz on spotify"), None);
        assert_eq!(p("Tile this window to the left"), Some(Tool::Tile { to: "left".into() }));
        assert_eq!(p("snap it right"), Some(Tool::Tile { to: "right".into() }));
        assert_eq!(p("make this window full screen"), Some(Tool::Tile { to: "fullscreen".into() }));
        assert_eq!(p("fullscreen"), Some(Tool::Tile { to: "fullscreen".into() }));
        assert_eq!(p("maximize this window"), Some(Tool::Tile { to: "fill".into() }));
        assert_eq!(p("center the window"), Some(Tool::Tile { to: "center".into() }));
        assert_eq!(p("What is on my screen?"), Some(Tool::Look { question: "What is on my screen?".into(), window: false }));
        assert_eq!(p("Describe this window"), Some(Tool::Look { question: "Describe this window".into(), window: true }));
        assert_eq!(p("what am I looking at"), Some(Tool::Look { question: "what am I looking at".into(), window: false }));
    }

    #[test]
    fn typing_and_keys() {
        assert_eq!(p("Type hello world"), Some(Tool::Type { text: "hello world".into(), enter: false }));
        // (the words as written: their case kept, quotes off)
        assert_eq!(p("type \"Dear Anna,\""), Some(Tool::Type { text: "Dear Anna,".into(), enter: false }));
        assert_eq!(p("Please type See you at 5 and press enter."), Some(Tool::Type { text: "See you at 5".into(), enter: true }));
        assert_eq!(p("Press control T"), Some(Tool::Keys { keys: "control t".into() }));
        assert_eq!(p("press enter"), Some(Tool::Keys { keys: "enter".into() }));
        assert_eq!(p("press super l"), None);
        assert_eq!(p("what type of dog is this"), None);
    }

    #[test]
    fn mishearings_put_right() {
        // (the recognizer's "Awesome, my screen." for "What's on my screen", 28 Nov)
        assert_eq!(p("Awesome, my screen."), Some(Tool::Look { question: "Awesome, my screen.".into(), window: false }));
        assert!(matches!(p("what some my screen"), Some(Tool::Look { .. })));
        assert!(matches!(p("watts on my screen"), Some(Tool::Look { .. })));
        assert_eq!(p("turn of the wifi"), Some(Tool::Act(Action::Wifi { on: false })));
        assert_eq!(p("turn the wifey off"), Some(Tool::Act(Action::Wifi { on: false })));
        assert_eq!(p("turn on why fi"), Some(Tool::Act(Action::Wifi { on: true })));
        assert_eq!(p("blue tooth on"), Some(Tool::Act(Action::Bluetooth { on: true })));
        assert_eq!(p("dark mood"), Some(Tool::Act(Action::Appearance { dark: true })));
        assert_eq!(p("go to space to"), Some(Tool::Act(Action::GoSpace { n: 2 })));
        assert_eq!(p("switch to space for"), Some(Tool::Act(Action::GoSpace { n: 4 })));
        assert_eq!(p("set a time for 5 minutes"), Some(Tool::Act(Action::Timer { secs: 300, label: String::new() })));
        assert_eq!(p("open u tube"), web("https://www.youtube.com", ""));
        assert_eq!(p("make it full screen"), Some(Tool::Tile { to: "fullscreen".into() }));
        assert_eq!(p("valium up"), Some(Tool::Act(Action::VolumeStep { up: true })));
        assert_eq!(fix("Turn of the Wi-Fi!"), "turn off the wifi");
        assert_eq!(fix("I'm off of it"), "i'm off of it");
    }

    #[test]
    fn the_rest_goes_to_the_model() {
        for t in ["Hello!", "How are you?", "Tell me a joke", "What's the capital of Australia?", "Summarize what you can do.", "How much disk space do I have?", "What's the weather like today?",
            "search the web for rust", "remind me to call mum at 6 pm", "what type of dog is this", "press the big red button", "Delete my Downloads folder", "what time is it", "why is the sky blue",
            "can you focus on the second paragraph", "open the pod bay doors", "show me how to cook rice", "start a new project in rust", "", "   "] {
            assert!(!matches!(p(t), Some(Tool::Act(Action::Dnd { .. })) | Some(Tool::Media { .. }) | Some(Tool::WebOpen { .. }) | Some(Tool::Tile { .. })), "{t}: {:?}", p(t));
            if !t.starts_with("remind") {
                assert_eq!(p(t), None, "{t}");
            }
        }
        // (too long to be a command)
        assert_eq!(p("open firefox and then go to the website about the history of the roman empire please"), None);
    }

    #[test]
    fn site_names() {
        assert_eq!(known_site("youtube"), Some("https://www.youtube.com"));
        assert_eq!(known_site("YouTube.com"), Some("https://www.youtube.com"));
        assert_eq!(site_title("www.youtube.com"), Some("YouTube"));
        assert_eq!(site_title("mail.google.com"), Some("Gmail"));
        assert_eq!(site_title("example.org"), None);
    }
}
