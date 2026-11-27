//! The text selected anywhere: the primary selection (`wl-paste --primary`),
//! else the clipboard's text when nothing is selected. One copy for every
//! reader: Super+Shift+G's web search (host/shell shortcuts.rs) and the text
//! actions popover (surfaces/textactions).

use serde_json::Value;

/// A selection's text from wl-paste (`primary`: the selection, else the
/// clipboard), "" when there's none or it isn't text; never waits long.
/// Blocking: on a thread
pub fn paste_text(primary: bool) -> String {
    let mut c = std::process::Command::new("timeout");
    c.args(["2", "wl-paste", "--no-newline", "--type", "text"]);
    if primary {
        c.arg("--primary");
    }
    c.stdin(std::process::Stdio::null()).stderr(std::process::Stdio::null());
    match c.output() {
        Ok(o) if o.status.success() => String::from_utf8_lossy(&o.stdout).into_owned(),
        _ => String::new(),
    }
}

/// The primary selection, or the clipboard when nothing is selected
pub fn pick(primary: &str, clipboard: &str) -> String {
    if primary.trim().is_empty() {
        clipboard.to_string()
    } else {
        primary.to_string()
    }
}

/// The selected text (or the clipboard's), as it is. Blocking: on a thread
pub fn read() -> String {
    let primary = paste_text(true);
    if !primary.trim().is_empty() {
        return primary;
    }
    paste_text(false)
}

/// What a selection's search looks for: its words run together, at most 400
/// characters ("": nothing to search)
pub fn search_words(text: &str) -> String {
    crate::weblink::search::words(text, 400)
}

/// Search the web for these words: the chosen engine's results (Google
/// unless Settings chose another), where links from Tessera open (the
/// quick-look browser unless Settings chose yours). False: nothing to search
pub fn search(cfg: &Value, text: &str) -> bool {
    let words = search_words(text);
    if words.is_empty() {
        return false;
    }
    let url = crate::weblink::search::url(cfg, &words);
    crate::weblink::open_with(cfg, &url);
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_selection_else_the_clipboard() {
        assert_eq!(pick("  water lily ", "copied"), "  water lily ");
        assert_eq!(pick(" \n", "copied"), "copied");
        assert_eq!(pick("", ""), "");
        assert_eq!(search_words("  water\n lily "), "water lily");
        assert_eq!(search_words(&"word ".repeat(200)).chars().count(), 399);
    }
}
