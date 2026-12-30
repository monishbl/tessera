//! Search's Quit rows: "quit webex" (or exit, close, force quit) quits an app
//! that runs; an app that runs with no window in sight has one under its own
//! name too, for when there's no Dock to right-click (30 Dec: Webex only
//! minimizes itself when it's closed). Added to the ranking's rows here.

use tessera_core::rank::{Row, Run};

/// An app that runs
#[derive(Clone, Debug, PartialEq)]
pub struct Running {
    pub id: String,
    pub name: String,
    pub icon: String,
    /// none of its windows is in sight
    pub hidden: bool,
}

/// The name asked for after "quit ", "force quit ", …
fn asked(text: &str) -> Option<String> {
    let t = text.trim_start().to_lowercase();
    ["force quit ", "quit ", "exit ", "close ", "kill "].iter().find_map(|v| t.strip_prefix(v)).map(|r| r.trim().to_string()).filter(|r| !r.is_empty())
}

/// Whether what's typed can have a Quit row (the running apps are read only then)
pub fn wanted(text: &str) -> bool {
    asked(text).is_some() || (text.trim().chars().count() >= 3 && !text.trim_start().starts_with(['?', '>', ':', '/']))
}

/// The name, or a word of it, starts so
fn named(name: &str, q: &str) -> bool {
    let n = name.to_lowercase();
    n.starts_with(q) || n.split([' ', '-']).any(|w| w.starts_with(q))
}

pub fn merge(text: &str, running: &[Running], rows: &mut Vec<Row>) {
    let row = |a: &Running| Row {
        section: "Running apps".into(),
        title: format!("Quit {}", a.name),
        subtitle: if a.hidden { "Running in the background".into() } else { String::new() },
        icon: a.icon.clone(),
        icon_fallback: "application-x-executable",
        run: Run::Quit(a.id.clone()),
        ..Default::default()
    };
    if let Some(q) = asked(text) {
        let mine: Vec<Row> = running.iter().filter(|a| named(&a.name, &q)).take(4).map(row).collect();
        rows.splice(0..0, mine);
    } else if wanted(text) {
        let q = text.trim().to_lowercase();
        rows.extend(running.iter().filter(|a| a.hidden && named(&a.name, &q)).take(2).map(row));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quit_rows() {
        let a = |id: &str, name: &str, hidden| Running { id: id.into(), name: name.into(), icon: String::new(), hidden };
        let run = [a("webex", "Webex", true), a("firefox", "Firefox", false), a("code", "Visual Studio Code", false)];
        let rows = |t: &str| {
            let mut v = vec![Row { title: "other".into(), ..Default::default() }];
            merge(t, &run, &mut v);
            v.into_iter().map(|r| r.title).collect::<Vec<_>>()
        };
        // (asked for by a verb: first, so Enter does it)
        assert_eq!(rows("quit webex"), ["Quit Webex", "other"]);
        assert_eq!(rows("Force quit fire"), ["Quit Firefox", "other"]);
        assert_eq!(rows("close studio"), ["Quit Visual Studio Code", "other"]);
        // (by its name: only one out of sight, and never what Enter does)
        assert_eq!(rows("webex"), ["other", "Quit Webex"]);
        assert_eq!(rows("firefox"), ["other"]);
        assert_eq!((rows("quit"), rows("quit "), rows("we"), rows("> webex")), (vec!["other".to_string()], vec!["other".to_string()], vec!["other".to_string()], vec!["other".to_string()]));
    }
}
