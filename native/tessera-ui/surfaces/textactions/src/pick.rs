//! Which actions a selection gets, and the plain words around them: a link
//! is opened, a word or two defined, a long passage summarised; everything
//! can be searched (unless the app is private), translated, rewritten and
//! copied as plain text.

/// One of the popover's actions
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    OpenLink,
    Search,
    Define,
    Translate,
    Summarise,
    /// opens its own list (Rewrite::ALL)
    Rewrite,
    CopyPlain,
}

/// Rewrite's choices
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Rewrite {
    Shorter,
    Friendlier,
    FixGrammar,
}

impl Rewrite {
    pub const ALL: [Rewrite; 3] = [Rewrite::Shorter, Rewrite::Friendlier, Rewrite::FixGrammar];

    pub fn label(self) -> &'static str {
        match self {
            Rewrite::Shorter => "Shorter",
            Rewrite::Friendlier => "Friendlier",
            Rewrite::FixGrammar => "Fix grammar",
        }
    }

    /// The result's heading
    pub fn title(self) -> &'static str {
        match self {
            Rewrite::Shorter => "Shorter",
            Rewrite::Friendlier => "Friendlier",
            Rewrite::FixGrammar => "Grammar fixed",
        }
    }

    pub fn instruction(self) -> &'static str {
        match self {
            Rewrite::Shorter => "Rewrite the text to be shorter and clearer, keeping its meaning and its language. Reply with the rewritten text only.",
            Rewrite::Friendlier => "Rewrite the text in a friendlier, warmer tone, keeping its meaning and its language. Reply with the rewritten text only.",
            Rewrite::FixGrammar => "Fix the spelling, grammar and punctuation of the text. Change nothing else and keep its language. Reply with the corrected text only.",
        }
    }
}

/// What the actions depend on beside the text
#[derive(Clone, Debug, Default)]
pub struct Context {
    /// the app the text came from is marked private: nothing leaves the computer
    pub private: bool,
    /// the search engine's name ("Google")
    pub engine: String,
    /// the language translations go into ("German")
    pub language: String,
}

/// The most of a selection that's worked on (a whole page selected by
/// accident stays a reasonable request)
pub const MOST: usize = 8000;

/// The selection, at most MOST characters, without its outer whitespace
pub fn clip(text: &str) -> String {
    let t = text.trim();
    if t.chars().count() <= MOST {
        t.to_string()
    } else {
        t.chars().take(MOST).collect()
    }
}

/// The selection as a link to open, when that's all it is: http(s)://…,
/// www.…, or a bare domain with a path ("example.com/a") or a known ending
/// ("example.com"). The address is given back ready to open (https:// added)
pub fn as_link(text: &str) -> Option<String> {
    let t = text.trim().trim_matches(|c| matches!(c, '<' | '>' | '"' | '\'' | '(' | ')'));
    if t.is_empty() || t.chars().any(char::is_whitespace) || t.chars().count() > 2048 {
        return None;
    }
    let lower = t.to_ascii_lowercase();
    if let Some(rest) = lower.strip_prefix("https://").or_else(|| lower.strip_prefix("http://")) {
        return host_ok(rest.split(['/', '?', '#']).next().unwrap_or("")).then(|| t.to_string());
    }
    if lower.contains("://") || lower.starts_with("mailto:") || t.contains('@') {
        return None;
    }
    let host = lower.split(['/', '?', '#']).next().unwrap_or("");
    let has_path = host.len() < lower.len();
    if !host_ok(host) {
        return None;
    }
    let tld = host.rsplit('.').next().unwrap_or("");
    if lower.starts_with("www.") || has_path || COMMON_TLDS.contains(&tld) {
        return Some(format!("https://{t}"));
    }
    None
}

/// Endings a bare word.word is taken as a domain for ("readme.md" isn't one)
const COMMON_TLDS: &[&str] = &["com", "org", "net", "io", "dev", "app", "edu", "gov", "co", "uk", "de", "fr", "in", "eu", "info", "me", "ai", "nl", "jp", "ca", "au", "us", "ch", "se", "no", "es", "it", "be", "at", "pl", "br", "ru"];

/// A host name: labels of letters, digits and dashes with a dot between at
/// least two of them (a port allowed), the last all letters; or localhost
fn host_ok(host: &str) -> bool {
    let host = host.rsplit_once('@').map_or(host, |(_, h)| h);
    let host = match host.rsplit_once(':') {
        Some((h, port)) if !port.is_empty() && port.chars().all(|c| c.is_ascii_digit()) => h,
        Some(_) => return false,
        None => host,
    };
    if host == "localhost" {
        return true;
    }
    let labels: Vec<&str> = host.split('.').collect();
    if labels.len() < 2 || labels.iter().any(|l| l.is_empty() || l.starts_with('-') || l.ends_with('-') || !l.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')) {
        return false;
    }
    // (an address: four numbers)
    if labels.len() == 4 && labels.iter().all(|l| l.chars().all(|c| c.is_ascii_digit())) {
        return true;
    }
    let last = labels[labels.len() - 1];
    last.len() >= 2 && last.chars().all(|c| c.is_ascii_alphabetic())
}

/// A word or two worth looking up in the dictionary: 1 to 3 words of
/// letters (an apostrophe or dash inside), at most 40 characters
pub fn word_to_define(text: &str) -> Option<String> {
    let t = text.trim().trim_matches(|c: char| c.is_ascii_punctuation() && c != '\'' && c != '-');
    let words: Vec<&str> = t.split_whitespace().collect();
    if words.is_empty() || words.len() > 3 || t.chars().count() > 40 {
        return None;
    }
    let ok = words.iter().all(|w| w.chars().next().is_some_and(char::is_alphabetic) && w.chars().all(|c| c.is_alphabetic() || c == '\'' || c == '-'));
    ok.then(|| words.join(" "))
}

pub fn word_count(text: &str) -> usize {
    text.split_whitespace().count()
}

/// Enough to be worth a summary
pub const SUMMARY_WORDS: usize = 25;

/// The actions for this selection, in the popover's order
pub fn actions(text: &str, cx: &Context) -> Vec<Action> {
    let t = text.trim();
    if t.is_empty() {
        return Vec::new();
    }
    let mut out = Vec::new();
    let link = as_link(t).is_some();
    if link {
        out.push(Action::OpenLink);
    }
    if !cx.private {
        out.push(Action::Search);
    }
    if !link {
        let letters = t.chars().any(char::is_alphabetic);
        if !cx.private && word_to_define(t).is_some() {
            out.push(Action::Define);
        }
        if letters {
            out.push(Action::Translate);
        }
        if word_count(t) >= SUMMARY_WORDS {
            out.push(Action::Summarise);
        }
        if letters && word_count(t) >= 2 {
            out.push(Action::Rewrite);
        }
    }
    out.push(Action::CopyPlain);
    out
}

/// An action's row in the list
pub fn label(a: Action, cx: &Context) -> String {
    match a {
        Action::OpenLink => "Open link".into(),
        Action::Search => format!("Search {}", if cx.engine.is_empty() { "Google" } else { &cx.engine }),
        Action::Define => "Define".into(),
        Action::Translate => format!("Translate to {}", if cx.language.is_empty() { "English" } else { &cx.language }),
        Action::Summarise => "Summarise".into(),
        Action::Rewrite => "Rewrite".into(),
        Action::CopyPlain => "Copy as plain text".into(),
    }
}

/// The selection as plain text: no zero-width or soft-hyphen characters,
/// no-break spaces as spaces, Windows line ends as \n, no spaces at line ends
pub fn plain_text(text: &str) -> String {
    let t = text.replace("\r\n", "\n").replace('\r', "\n");
    let t: String = t
        .chars()
        .filter(|c| !matches!(c, '\u{200b}' | '\u{200c}' | '\u{200d}' | '\u{2060}' | '\u{feff}' | '\u{00ad}'))
        .map(|c| if matches!(c, '\u{00a0}' | '\u{202f}' | '\u{2007}') { ' ' } else { c })
        .collect();
    t.lines().map(str::trim_end).collect::<Vec<_>>().join("\n").trim().to_string()
}

/// A model's answer as text to copy or put back: no code fences round it,
/// no "Here is…:" line before it, no quotes round all of it
pub fn clean_answer(answer: &str) -> String {
    let mut t = answer.trim().to_string();
    if t.starts_with("```") {
        let body = t.trim_start_matches('`');
        let body = body.split_once('\n').map_or("", |(_, b)| b);
        t = body.trim_end().trim_end_matches('`').trim().to_string();
    }
    if let Some((first, rest)) = t.split_once('\n') {
        let f = first.trim().to_lowercase();
        if (f.starts_with("here is") || f.starts_with("here's") || f.starts_with("sure")) && f.ends_with(':') {
            t = rest.trim().to_string();
        }
    }
    for (a, b) in [('"', '"'), ('“', '”'), ('«', '»')] {
        if t.len() > 2 && t.starts_with(a) && t.ends_with(b) && !t[a.len_utf8()..t.len() - b.len_utf8()].contains([a, b]) {
            t = t[a.len_utf8()..t.len() - b.len_utf8()].trim().to_string();
        }
    }
    t
}

/// The one line shown above the actions: the selection, short
pub fn preview(text: &str) -> String {
    tessera_core::weblink::search::short(text, 60)
}

/// The language for translations: the setting (a code like "de"), else the
/// system's (LANG/LC_MESSAGES, "de_DE.UTF-8"), else English. (code, name)
pub fn target_language(setting: &str, env_lang: &str) -> (String, String) {
    let pick = |s: &str| -> String {
        let s = s.split(['.', '@']).next().unwrap_or("");
        let code = s.split(['_', '-']).next().unwrap_or("").to_ascii_lowercase();
        if code == "c" || code == "posix" {
            String::new()
        } else {
            code
        }
    };
    let mut code = pick(setting);
    if code.is_empty() {
        code = pick(env_lang);
    }
    if code.is_empty() {
        code = "en".into();
    }
    let name = language_name(&code);
    (code, name)
}

/// A language's English name for the prompt and the list
pub fn language_name(code: &str) -> String {
    let n = match code {
        "en" => "English",
        "de" => "German",
        "fr" => "French",
        "es" => "Spanish",
        "it" => "Italian",
        "pt" => "Portuguese",
        "nl" => "Dutch",
        "pl" => "Polish",
        "ru" => "Russian",
        "uk" => "Ukrainian",
        "tr" => "Turkish",
        "ar" => "Arabic",
        "hi" => "Hindi",
        "bn" => "Bengali",
        "ta" => "Tamil",
        "te" => "Telugu",
        "mr" => "Marathi",
        "kn" => "Kannada",
        "ml" => "Malayalam",
        "gu" => "Gujarati",
        "ur" => "Urdu",
        "ja" => "Japanese",
        "ko" => "Korean",
        "zh" => "Chinese",
        "sv" => "Swedish",
        "da" => "Danish",
        "no" | "nb" | "nn" => "Norwegian",
        "fi" => "Finnish",
        "el" => "Greek",
        "cs" => "Czech",
        "hu" => "Hungarian",
        "ro" => "Romanian",
        "he" => "Hebrew",
        "id" => "Indonesian",
        "vi" => "Vietnamese",
        "th" => "Thai",
        _ => return code.to_string(),
    };
    n.to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cx() -> Context {
        Context { private: false, engine: "Google".into(), language: "German".into() }
    }

    #[test]
    fn links_are_found_and_made_ready_to_open() {
        assert_eq!(as_link("https://example.com/a?b=1#c"), Some("https://example.com/a?b=1#c".into()));
        assert_eq!(as_link("  http://localhost:8080/x \n"), Some("http://localhost:8080/x".into()));
        assert_eq!(as_link("<https://tessera.monishbl.in>"), Some("https://tessera.monishbl.in".into()));
        assert_eq!(as_link("www.example.org"), Some("https://www.example.org".into()));
        assert_eq!(as_link("example.com"), Some("https://example.com".into()));
        assert_eq!(as_link("github.com/monishbl/tessera"), Some("https://github.com/monishbl/tessera".into()));
        assert_eq!(as_link("192.168.1.1/admin"), Some("https://192.168.1.1/admin".into()));
        // not links
        for t in ["readme.md", "hello world", "e.g.", "3.14", "user@example.com", "mailto:a@b.co", "ftp://x.org", "https://", "https://exa mple.com", "file.tar.gz", "v1.2.3", "a..b.com", "-x.com"] {
            assert_eq!(as_link(t), None, "{t}");
        }
    }

    #[test]
    fn a_word_or_two_can_be_defined() {
        assert_eq!(word_to_define(" serendipity. "), Some("serendipity".into()));
        assert_eq!(word_to_define("ice cream"), Some("ice cream".into()));
        assert_eq!(word_to_define("o'clock"), Some("o'clock".into()));
        assert_eq!(word_to_define("well-being"), Some("well-being".into()));
        assert_eq!(word_to_define("Straße"), Some("Straße".into()));
        assert_eq!(word_to_define("four words are too many"), None);
        assert_eq!(word_to_define("R2D2"), None);
        assert_eq!(word_to_define("42"), None);
        assert_eq!(word_to_define(""), None);
    }

    #[test]
    fn actions_follow_the_selection() {
        use Action::*;
        assert_eq!(actions("https://example.com", &cx()), vec![OpenLink, Search, CopyPlain]);
        assert_eq!(actions("serendipity", &cx()), vec![Search, Define, Translate, CopyPlain]);
        assert_eq!(actions("see you tomorrow", &cx()), vec![Search, Define, Translate, Rewrite, CopyPlain]);
        let long = "word ".repeat(30);
        assert_eq!(actions(&long, &cx()), vec![Search, Translate, Summarise, Rewrite, CopyPlain]);
        assert_eq!(actions("12345", &cx()), vec![Search, CopyPlain]);
        assert!(actions("  \n ", &cx()).is_empty());
        // a private app: nothing that goes on the web
        let p = Context { private: true, ..cx() };
        assert_eq!(actions("serendipity", &p), vec![Translate, CopyPlain]);
        assert_eq!(actions("https://example.com", &p), vec![OpenLink, CopyPlain]);
    }

    #[test]
    fn labels_name_the_engine_and_language() {
        assert_eq!(label(Action::Search, &cx()), "Search Google");
        assert_eq!(label(Action::Translate, &cx()), "Translate to German");
        assert_eq!(label(Action::Search, &Context::default()), "Search Google");
        assert_eq!(label(Action::Translate, &Context::default()), "Translate to English");
    }

    #[test]
    fn plain_text_drops_invisible_characters() {
        assert_eq!(plain_text("a\u{200b}b\u{00a0}c  \r\nd\u{00ad}e \n"), "ab c\nde");
        assert_eq!(plain_text("  x  "), "x");
    }

    #[test]
    fn answers_lose_their_wrapping() {
        assert_eq!(clean_answer("```\nfixed text\n```"), "fixed text");
        assert_eq!(clean_answer("```text\nfixed\n```"), "fixed");
        assert_eq!(clean_answer("Here is the shorter version:\nShort."), "Short.");
        assert_eq!(clean_answer("\"Quoted all round\""), "Quoted all round");
        assert_eq!(clean_answer("“Curly”"), "Curly");
        assert_eq!(clean_answer("\"a\" and \"b\""), "\"a\" and \"b\"");
        assert_eq!(clean_answer("  plain \n"), "plain");
    }

    #[test]
    fn the_language_is_the_settings_else_the_systems() {
        assert_eq!(target_language("", "de_DE.UTF-8"), ("de".into(), "German".into()));
        assert_eq!(target_language("fr", "de_DE.UTF-8"), ("fr".into(), "French".into()));
        assert_eq!(target_language("", "C.UTF-8"), ("en".into(), "English".into()));
        assert_eq!(target_language("", ""), ("en".into(), "English".into()));
        assert_eq!(target_language("pt-BR", ""), ("pt".into(), "Portuguese".into()));
        assert_eq!(target_language("xx", ""), ("xx".into(), "xx".into()));
    }

    #[test]
    fn a_long_selection_is_clipped() {
        assert_eq!(clip("  a  "), "a");
        assert_eq!(clip(&"x".repeat(MOST + 10)).chars().count(), MOST);
    }
}
