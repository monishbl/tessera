//! What Settings' search finds: section names, and every row, group and
//! part on the real pages (#887): each Rust page is built as it would show
//! now, in this look, with nothing it asks for run (model::while_indexing),
//! and its rows' labels and details, its groups' and parts' titles are
//! read (`from_page`). So a hit is always a row the page has, rows whose
//! label is made at run time (devices, accounts, displays, health checks)
//! are found, and the look's own rows only in that look. The frozen QML
//! pages aren't read any more.
//!
//! Before (and kept for the tests): the QML page files' captions
//! (SettingsIndex.js's `captions`) and the Rust sources' (`rust_captions`).

use super::map;
use super::model::{BKind, Kind, Page};

/// Every page the Rust Settings builds (pages/*/mod.rs `build`): the search
/// list is made from each of them
pub const PAGE_IDS: &[&str] = &[
    "appearance", "appearance/glass", "wallpaper", "desktop", "menubar", "lock",
    "notifications", "notifications/island", "notifications/startup", "notifications/digest", "focus", "windowrules",
    "displays", "sound", "network", "phone", "printers",
    "mouse", "mouse/gestures", "shortcuts", "automations",
    "accounts", "calendar", "ai", "ai/models", "ai/assistant", "ai/privacy", "ai/sidebar", "ai/writing", "ai/circle", "ai/voice", "defaultapps",
    "security", "biometrics", "power", "power/cooldown", "accessibility", "health", "screentime",
    "update", "update/options", "update/back", "update/snapshots", "about", "about/backup", "about/bugreport", "about/loginitems",
];

/// What the search finds on one page as it was just built: its subpage
/// title, its groups' and parts' titles, its rows' labels with their
/// details (a row in a closed More options too: a hit opens it); not a
/// popover's rows, nor a line of text, nor a label too short or still
/// loading ("…")
pub fn from_page(page_id: &str, p: &Page) -> Vec<Entry> {
    let mut out: Vec<Entry> = Vec::new();
    let mut add = |text: &str, detail: &str| {
        let text = text.trim();
        if text.chars().count() < 3 || text.ends_with('…') || out.iter().any(|e| e.text == text) {
            return;
        }
        out.push(Entry { page: page_id.to_string(), text: text.to_string(), detail: detail.trim().to_string(), section: false, line: 0 });
    };
    if !p.title.is_empty() {
        add(&p.title, "");
    }
    for b in &p.blocks {
        if b.popover {
            continue;
        }
        if matches!(b.kind, BKind::Group | BKind::Heading) && !b.title.is_empty() {
            add(&b.title, "");
        }
        for r in &b.rows {
            if matches!(r.kind, Kind::Row | Kind::Link) && !r.label.is_empty() {
                add(&r.label, &r.detail);
            }
        }
    }
    out
}

/// The search list from the pages as built (`from_page` for each), in
/// PAGE_IDS' order; a row two pages show is found on each
pub fn from_pages(pages: &[(String, Page)]) -> Vec<Entry> {
    pages.iter().flat_map(|(id, p)| from_page(id, p)).collect()
}

#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    pub page: String,
    pub text: String,
    pub detail: String,
    /// a section's name (go to the page, not a row on it)
    pub section: bool,
    line: usize,
}

#[derive(Debug)]
enum Ev {
    Open,
    Close,
    Look(bool), // material
    Caption { key: String, material: Option<String>, glass: String },
}

/// Strings and comments blanked to the same length (their braces don't count)
fn code_of(text: &str) -> Vec<u8> {
    let b = text.as_bytes();
    let mut out = b.to_vec();
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'"' {
            let start = i;
            i += 1;
            while i < b.len() && b[i] != b'"' {
                if b[i] == b'\\' {
                    i += 1;
                }
                i += 1;
            }
            for c in out.iter_mut().take(i.min(b.len())).skip(start + 1) {
                *c = b' ';
            }
            i += 1;
        } else if b[i] == b'/' && b.get(i + 1) == Some(&b'/') {
            for c in out.iter_mut().skip(i) {
                *c = b' ';
            }
            break;
        } else {
            i += 1;
        }
    }
    out
}

/// A line's braces, captions and look conditions, in the order they come
fn events(text: &str) -> Vec<(usize, Ev)> {
    let code = code_of(text);
    let code_s = String::from_utf8_lossy(&code).into_owned();
    let mut out: Vec<(usize, Ev)> = Vec::new();
    for (k, c) in code.iter().enumerate() {
        if *c == b'{' {
            out.push((k, Ev::Open));
        } else if *c == b'}' {
            out.push((k, Ev::Close));
        }
    }
    // `(visible|active): *!?Theme.material *($|;|&&)`
    for key in ["visible:", "active:"] {
        let mut from = 0;
        while let Some(p) = code_s[from..].find(key) {
            let at = from + p;
            from = at + key.len();
            if at > 0 && code_s.as_bytes()[at - 1].is_ascii_alphanumeric() {
                continue;
            }
            let rest = code_s[from..].trim_start();
            let (neg, rest) = match rest.strip_prefix('!') {
                Some(r) => (true, r),
                None => (false, rest),
            };
            if let Some(after) = rest.strip_prefix("Theme.material") {
                let after = after.trim_start();
                if after.is_empty() || after.starts_with(';') || after.starts_with("&&") {
                    out.push((at, Ev::Look(!neg)));
                }
            }
        }
    }
    // `(label|title|detail|pageTitle): (?:Theme.material ? "a" : )?"b"`
    for key in ["label", "title", "detail", "pageTitle"] {
        let pat = format!("{key}: ");
        let mut from = 0;
        while let Some(p) = text[from..].find(&pat) {
            let at = from + p;
            from = at + pat.len();
            // (a whole word: not "sublabel: ")
            if at > 0 && (text.as_bytes()[at - 1].is_ascii_alphanumeric() || text.as_bytes()[at - 1] == b'_') {
                continue;
            }
            if code.get(at) == Some(&b' ') {
                continue; // (inside a string or comment)
            }
            let rest = &text[from..];
            let quoted = |s: &str| -> Option<(String, usize)> {
                let s2 = s.strip_prefix('"')?;
                let end = s2.find('"')?;
                Some((s2[..end].to_string(), end + 2))
            };
            if let Some(r) = rest.strip_prefix("Theme.material ? ") {
                if let Some((m, n)) = quoted(r) {
                    if let Some(r2) = r[n..].strip_prefix(" : ") {
                        if let Some((g, _)) = quoted(r2) {
                            out.push((at, Ev::Caption { key: key.into(), material: Some(m), glass: g }));
                        }
                    }
                }
            } else if let Some((g, _)) = quoted(rest) {
                out.push((at, Ev::Caption { key: key.into(), material: None, glass: g }));
            }
        }
    }
    out.sort_by_key(|e| e.0);
    out
}

/// One page file's captions for a look: (line, key, text)
pub fn captions(text: &str, material: bool) -> Vec<(usize, String, String)> {
    let lines: Vec<(usize, Vec<(usize, Ev)>)> = text.lines().enumerate().map(|(i, l)| (i + 1, events(l))).collect();
    // the blocks (numbered by their opening brace) and the look each is for
    let mut look_of: std::collections::HashMap<usize, bool> = Default::default();
    let mut next = 0;
    let mut open: Vec<usize> = Vec::new();
    for (_, evs) in &lines {
        for (_, e) in evs {
            match e {
                Ev::Open => {
                    open.push(next);
                    next += 1;
                }
                Ev::Close => {
                    open.pop();
                }
                Ev::Look(m) => {
                    if let Some(b) = open.last() {
                        look_of.insert(*b, *m);
                    }
                }
                _ => {}
            }
        }
    }
    let mut out = Vec::new();
    let mut next = 0;
    let mut open: Vec<usize> = Vec::new();
    for (n, evs) in &lines {
        for (_, e) in evs {
            match e {
                Ev::Open => {
                    open.push(next);
                    next += 1;
                }
                Ev::Close => {
                    open.pop();
                }
                Ev::Caption { key, material: m, glass } => {
                    if open.iter().any(|b| look_of.get(b) == Some(&!material)) {
                        continue;
                    }
                    let said = if material { m.clone().unwrap_or_else(|| glass.clone()) } else { glass.clone() };
                    if !said.is_empty() {
                        out.push((*n, key.clone(), said));
                    }
                }
                _ => {}
            }
        }
    }
    out
}

/// The index from the page files (name without .qml, text), in file order
pub fn build(files: &[(String, String)], material: bool) -> Vec<Entry> {
    let mut out: Vec<Entry> = Vec::new();
    for (file, text) in files {
        let mut last: Option<usize> = None;
        for (line, key, said) in captions(text, material) {
            if said.contains('+') || said.chars().count() < 3 {
                continue;
            }
            if key == "detail" {
                if let Some(i) = last {
                    let page = map::page_of_file(file).0;
                    if out[i].page == page && line - out[i].line <= 3 {
                        out[i].detail = said;
                    }
                }
                continue;
            }
            let (page, _) = map::page_of_file(file);
            if out.iter().any(|e| e.page == page && e.text == said) {
                // (QML still moves `last` to it)
                last = None;
                continue;
            }
            out.push(Entry { page, text: said, detail: String::new(), section: false, line });
            last = Some(out.len() - 1);
        }
    }
    // (rows the Rust pages leave out: no hit that opens a page without them)
    out.retain(|e| !LEFT_OUT.contains(&e.text.as_str()));
    // The Rust pages' own rows: the QML page files are frozen, so a row
    // added to a Rust page since is found only here. One the QML pages
    // have, in either look, isn't added again: on its page, or on another
    // page of its section (a QML file and a Rust file can split a
    // section's pages differently), unless the Rust row is on a subpage of
    // that page (it says where the row really is). The QML's say which
    // look shows a row; the Rust captions here don't know
    let section = |p: &str| map::section_of(p).map(|s| s.id);
    let mut qml: Vec<(String, String)> = Vec::new();
    for (file, text) in files {
        let page = map::page_of_file(file).0;
        for look in [false, true] {
            for (_, key, said) in captions(text, look) {
                if key != "detail" {
                    qml.push((page.clone(), said));
                }
            }
        }
    }
    for (page, text, detail) in rust_entries() {
        let in_qml = qml.iter().any(|(p, t)| *t == text && (*p == page || (section(p).is_some() && section(p) == section(&page) && !page.starts_with(&format!("{p}/")))));
        let have = in_qml || out.iter().any(|e| e.page == page && e.text == text);
        if !have {
            out.push(Entry { page, text, detail, section: false, line: 0 });
        }
    }
    out
}

/// Captions in the QML page files whose rows the Rust Settings doesn't show
/// (their settings do nothing in the Rust shell: phone.dock has no Dock item,
/// performance.keepPanelsLoaded is the QML shell's PanelLoader)
pub const LEFT_OUT: &[&str] = &["Show the phone in the Dock", "Keep panels loaded"];

/// Every Rust settings page's source, compiled in, so rows only the Rust
/// pages have are found too (audit #130): (the file's page, its source,
/// functions in it that build another page). A file of helpers is under
/// the page that shows them. (Not here: input/keymap.rs,
/// system/art.rs, about/sysinfo.rs, about/version.rs and keys.rs, whose
/// rows, if any, are built from names known at run time.)
const RUST_PAGES: &[(&str, &str, &[(&str, &str)])] = &[
    // look
    ("appearance", include_str!("pages/look/appearance.rs"), &[("glass", "appearance/glass")]),
    ("appearance", include_str!("pages/look/desktoplook.rs"), &[]),
    ("appearance", include_str!("pages/look/glassplugin.rs"), &[]),
    ("wallpaper", include_str!("pages/look/wallpaper.rs"), &[]),
    ("desktop", include_str!("pages/look/desktop.rs"), &[]),
    ("menubar", include_str!("pages/look/menubar.rs"), &[]),
    ("lock", include_str!("pages/look/lock.rs"), &[]),
    // notify
    ("notifications", include_str!("pages/notify/notifications.rs"), &[("island", "notifications/island"), ("startup", "notifications/startup")]),
    ("notifications/digest", include_str!("pages/notify/digest.rs"), &[]),
    ("focus", include_str!("pages/notify/focus.rs"), &[]),
    ("windowrules", include_str!("pages/notify/windowrules.rs"), &[]),
    // devices
    ("displays", include_str!("pages/devices/displays.rs"), &[]),
    ("sound", include_str!("pages/devices/sound.rs"), &[]),
    ("network", include_str!("pages/devices/network.rs"), &[]),
    ("phone", include_str!("pages/devices/phone.rs"), &[]),
    ("printers", include_str!("pages/devices/printers.rs"), &[]),
    // input
    ("mouse", include_str!("pages/input/mouse.rs"), &[]),
    ("mouse/gestures", include_str!("pages/input/gestures.rs"), &[]),
    ("shortcuts", include_str!("pages/input/shortcuts.rs"), &[]),
    ("shortcuts", include_str!("pages/input/dictation.rs"), &[]),
    ("shortcuts", include_str!("pages/input/voice.rs"), &[]),
    ("shortcuts", include_str!("pages/input/importexport.rs"), &[]),
    // accounts
    ("accounts", include_str!("pages/accounts/accounts.rs"), &[]),
    ("calendar", include_str!("pages/accounts/calendar.rs"), &[]),
    ("defaultapps", include_str!("pages/accounts/defaultapps.rs"), &[]),
    // AI & Sidebar (28 Nov: its overview, and a page for each part)
    ("ai", include_str!("pages/ai/mod.rs"), &[]),
    ("ai/models", include_str!("pages/ai/models.rs"), &[]),
    ("ai/models", include_str!("pages/accounts/ai.rs"), &[("sidebar_page", "ai/sidebar"), ("sidebar", "ai/sidebar"), ("live_translate", "ai/writing")]),
    ("ai/assistant", include_str!("pages/accounts/assistant.rs"), &[]),
    // (voice commands: a part of Keyboard, and on the Assistant page too)
    ("ai/assistant", include_str!("pages/input/voice.rs"), &[]),
    ("ai/privacy", include_str!("pages/ai/privacy.rs"), &[]),
    ("ai/writing", include_str!("pages/ai/writing.rs"), &[]),
    ("ai/circle", include_str!("pages/ai/circle.rs"), &[]),
    ("ai/voice", include_str!("pages/ai/voice.rs"), &[]),
    // system
    ("security", include_str!("pages/system/security.rs"), &[("biometrics", "biometrics"), ("sheet", "biometrics"), ("camera_row", "biometrics")]),
    ("power", include_str!("pages/system/power.rs"), &[("cooldown", "power/cooldown")]),
    ("accessibility", include_str!("pages/system/access.rs"), &[]),
    ("health", include_str!("pages/system/health.rs"), &[]),
    ("automations", include_str!("pages/system/automations.rs"), &[]),
    ("screentime", include_str!("pages/system/screentime.rs"), &[]),
    // about
    ("update", include_str!("pages/about/update.rs"), &[("options", "update/options"), ("back", "update/back")]),
    ("update/snapshots", include_str!("pages/about/snapshots.rs"), &[]),
    ("about", include_str!("pages/about/about.rs"), &[]),
    // (System health: a part of the one Health page now)
    ("health", include_str!("pages/about/health.rs"), &[]),
    ("about/backup", include_str!("pages/about/backup.rs"), &[]),
    ("about/bugreport", include_str!("pages/about/bugreport.rs"), &[]),
    ("about/loginitems", include_str!("pages/about/loginitems.rs"), &[]),
];

/// Every Rust page's captions (RUST_PAGES), as (page, text, detail)
fn rust_entries() -> Vec<(String, String, String)> {
    let mut out = Vec::new();
    for (page, src, fns) in RUST_PAGES {
        out.extend(rust_captions(src, page, fns));
    }
    out
}

/// A string literal's text from just after its opening quote (None: no
/// closing quote on the line)
fn literal_at(s: &str) -> Option<String> {
    let mut out = String::new();
    let mut chars = s.chars();
    while let Some(c) = chars.next() {
        match c {
            '"' => return Some(out),
            '\\' => match chars.next() {
                Some('n') => out.push(' '),
                Some(e) => out.push(e),
                None => return None,
            },
            c => out.push(c),
        }
    }
    None
}

/// A Rust page's captions: `Row::new("…")`, `Row::link("…")` and `group("…")`, each with the
/// `.detail("…")` that follows it (within 3 lines), as (page, text,
/// detail). The page is `page`, or another for the functions named in
/// `fns`; a caption built at run time (format!) isn't seen.
fn rust_captions(src: &str, page: &str, fns: &[(&str, &str)]) -> Vec<(String, String, String)> {
    let mut out: Vec<(String, String, String)> = Vec::new();
    let mut here = page.to_string();
    let mut last: Option<(usize, usize)> = None; // (entry, line)
    for (n, line) in src.lines().enumerate() {
        // (the file's tests, at its end; an item's own #[cfg(test)] inside isn't that)
        if line.starts_with("#[cfg(test)]") {
            break;
        }
        if let Some(rest) = line.strip_prefix("pub fn ").or_else(|| line.strip_prefix("fn ")) {
            let name = rest.split(|c: char| c == '(' || c == '<').next().unwrap_or("");
            here = fns.iter().find(|f| f.0 == name).map_or(page, |f| f.1).to_string();
            last = None;
        }
        let mut found: Vec<(usize, bool, String)> = Vec::new(); // (where, a detail, text)
        for (pat, detail) in [("Row::new(\"", false), ("Row::link(\"", false), ("group(\"", false), (".detail(\"", true)] {
            let mut from = 0;
            while let Some(p) = line[from..].find(pat) {
                let at = from + p;
                from = at + pat.len();
                if let Some(text) = literal_at(&line[from..]) {
                    found.push((at, detail, text));
                }
            }
        }
        found.sort_by_key(|f| f.0);
        for (_, detail, text) in found {
            if detail {
                if let Some((i, l)) = last {
                    if n - l <= 3 && out[i].2.is_empty() {
                        out[i].2 = text;
                    }
                }
                continue;
            }
            if text.chars().count() < 3 || text.ends_with('…') || out.iter().any(|e| e.0 == here && e.1 == text) {
                last = None;
                continue;
            }
            out.push((here.clone(), text, String::new()));
            last = Some((out.len() - 1, n));
        }
    }
    out
}

/// The page files beside the shell (shell/modules/settings/pages/*.qml)
pub fn read_pages() -> Vec<(String, String)> {
    let Some(dir) = crate::util::asset("shell/modules/settings/pages") else { return Vec::new() };
    let mut files: Vec<(String, String)> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let p = e.path();
            let name = p.file_name()?.to_str()?.strip_suffix(".qml")?.to_string();
            Some((name, std::fs::read_to_string(&p).ok()?))
        })
        .collect();
    // (grep reads them in the shell's glob order)
    files.sort_by(|a, b| a.0.cmp(&b.0));
    files
}

/// The results for a search: sections whose name has every word, then the
/// rows (with their page's name) that do; 60 at most
pub fn search(index: &[Entry], query: &str) -> Vec<Entry> {
    let q = map::search_query(&query.trim().to_lowercase());
    if q.is_empty() {
        return Vec::new();
    }
    let words: Vec<&str> = q.split_whitespace().collect();
    let hit = |s: &str| {
        let s = s.to_lowercase();
        words.iter().all(|w| s.contains(w))
    };
    let mut out = Vec::new();
    for s in map::SECTIONS {
        if hit(s.name) {
            out.push(Entry { page: s.id.into(), text: s.name.into(), detail: String::new(), section: true, line: 0 });
        }
    }
    for e in index {
        let name = map::section_of(&e.page).map_or("", |s| s.name);
        if hit(&format!("{} {} {}", e.text, e.detail, name)) {
            out.push(e.clone());
        }
    }
    out.truncate(60);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const PAGE: &str = r#"Column {
    Group {
        title: "Behaviour"
        Row {
            label: "Show the dock"
            detail: "Hides when you want"
            Switch {}
        }
        Row {
            visible: Theme.material // (Material only)
            label: "App names"
        }
        Row {
            visible: !Theme.material
            label: "Magnification"
        }
        Row { label: Theme.material ? "Colours" : "Accent"; detail: "x" + y }
        Text { text: "label: \"not this\"" } // label: "nor this"
    }
}
"#;

    #[test]
    fn the_search_list_is_the_pages_as_built() {
        use super::super::model::Row;
        // (#887) rows the page has, made at run time too; not hidden ones,
        // nor a popover's, nor text lines
        let mut p = Page::default();
        let name = format!("{} Headphones", "Pixel Buds");
        p.group("Devices").row(Row::new(name.clone()).detail("Connected")).row(Row::new("Hidden").visible(false));
        p.group("").row(Row::text("Some words"));
        p.group("Menu").popover().row(Row::new("In a popover"));
        p.group("Advanced").row(Row::new("Loading…")).row(Row::link("Glass", "appearance/glass"));
        let idx = from_pages(&[("sound".to_string(), p)]);
        let texts: Vec<&str> = idx.iter().map(|e| e.text.as_str()).collect();
        assert_eq!(texts, ["Devices", "Pixel Buds Headphones", "Advanced", "Glass"]);
        assert_eq!(idx[1].detail, "Connected");
        assert!(idx.iter().all(|e| e.page == "sound" && !e.section));
        let r = search(&idx, "buds");
        assert_eq!(r[0].text, "Pixel Buds Headphones");
        // (every page the Rust Settings has is in the list it's built from)
        for (page, _, fns) in RUST_PAGES {
            assert!(PAGE_IDS.contains(page), "{page}");
            for (_, sub) in fns.iter() {
                assert!(PAGE_IDS.contains(sub), "{sub}");
            }
        }
    }

    #[test]
    fn captions_per_look() {
        let g: Vec<String> = captions(PAGE, false).into_iter().map(|c| c.2).collect();
        // ("x" too, as SettingsIndex.js gives it: Settings.qml drops captions under 3 characters)
        assert_eq!(g, ["Behaviour", "Show the dock", "Hides when you want", "Magnification", "Accent", "x"]);
        let m: Vec<String> = captions(PAGE, true).into_iter().map(|c| c.2).collect();
        assert_eq!(m, ["Behaviour", "Show the dock", "Hides when you want", "App names", "Colours", "x"]);
    }

    #[test]
    fn rows_with_their_details_and_pages() {
        let idx = build(&[("dock".into(), PAGE.into())], false);
        assert_eq!(idx[1].text, "Show the dock");
        assert_eq!(idx[1].detail, "Hides when you want");
        assert_eq!(idx[1].page, "menubar");
        let r = search(&idx, "show dock");
        assert_eq!(r[0].text, "Show the dock");
        // a section by name, and the rows on its page
        let r = search(&idx, "menu bar");
        assert!(r[0].section && r[0].page == "menubar");
        assert!(search(&idx, "  ").is_empty());
    }

    #[test]
    fn rust_page_captions_with_their_details_and_pages() {
        let src = "pub fn page(cx: &mut Ctx, p: &mut Page) {\n    p.group(\"Tessera\")\n        .row(Row::new(\"Follow \\\"beta\\\"\").detail(\"Which one\").switch(a, b))\n        .row(Row::new(name).detail(\"not this\"));\n    p.group(\"\").row(Row::new(\"Loading…\"));\n}\npub fn options(cx: &mut Ctx, p: &mut Page) {\n    p.group(\"\").row(Row::new(\"Snapshots\"));\n}\n#[cfg(test)]\nmod tests { fn t() { Row::new(\"Not a row\"); } }\n";
        let got = rust_captions(src, "update", &[("options", "update/options")]);
        assert_eq!(
            got,
            vec![
                ("update".to_string(), "Tessera".to_string(), String::new()),
                ("update".to_string(), "Follow \"beta\"".to_string(), "Which one".to_string()),
                ("update/options".to_string(), "Snapshots".to_string(), String::new()),
            ]
        );
    }

    #[test]
    fn rows_only_the_rust_pages_have_are_found_and_left_out_ones_arent() {
        let idx = build(&read_pages(), false);
        assert!(idx.iter().any(|e| e.page == "update" && e.text == "Set up the rest of Tessera"));
        assert!(idx.iter().any(|e| e.page == "update/options" && e.text == "Snapshots in the boot menu"));
        for gone in LEFT_OUT {
            assert!(!idx.iter().any(|e| e.text == *gone), "{gone}");
        }
        let r = search(&idx, "rest of tessera");
        assert!(r.iter().any(|e| e.page == "update"));
    }

    #[test]
    fn every_rust_page_is_searched() {
        let idx = build(&read_pages(), false);
        // (Software Update's row, only in the Rust page)
        let r = search(&idx, "set up the rest");
        assert!(r.iter().any(|e| e.page == "update" && e.text == "Set up the rest of Tessera"), "{r:?}");
        // (each Rust page file gives the index something, and nothing twice)
        for (page, src, fns) in RUST_PAGES {
            let got = rust_captions(src, page, fns);
            assert!(!got.is_empty(), "{page}: no captions read");
        }
        let mut seen = std::collections::HashSet::new();
        for e in &idx {
            assert!(seen.insert((e.page.clone(), e.text.clone())), "twice: {} / {}", e.page, e.text);
        }
        // (a Rust row the QML pages have already isn't added again)
        assert_eq!(idx.iter().filter(|e| e.page == "menubar" && e.text == "Show the dock").count(), 1);
    }

    #[test]
    fn the_real_pages_are_found() {
        let files = read_pages();
        assert!(files.len() > 40);
        let idx = build(&files, false);
        assert!(idx.iter().any(|e| e.page == "menubar" && e.text == "Show the dock"));
        assert!(idx.iter().any(|e| e.page == "appearance" && e.text == "Reduce transparency"));
        let m = build(&files, true);
        assert!(!m.iter().any(|e| e.page == "appearance" && e.text == "Reduce transparency"));
    }

    /// A row's label is on a page: read from its sources (`rust_entries`),
    /// or, for a label built by a helper (a form field, a part's heading, a
    /// subpage's title), written in a source file that page shows
    fn on_page(page: &str, label: &str) -> bool {
        let lit = format!("\"{label}\"");
        rust_entries().iter().any(|e| e.0 == page && e.1 == label) || RUST_PAGES.iter().any(|(p, src, fns)| (*p == page || fns.iter().any(|f| f.1 == page)) && src.contains(&lit))
    }

    #[test]
    fn old_ids_and_rows_go_where_they_live_now() {
        // (28 Nov) the rows of AI & Sidebar's one page, Assistant's section,
        // Appearance's Circle to Search and the digest's private apps, as
        // they were: each opens a page Settings has, with the row on it
        const OLD: &[(&str, &[&str])] = &[
            (
                "ai",
                &[
                    "Your models", "Selected model", "Add model", "Edit model", "Display name", "Provider", "Model ID", "Authentication", "API base URL",
                    "Google Cloud project", "Location", "API key", "OAuth access token", "Max output tokens", "Reads pictures", "Adaptive thinking",
                    "Conversation", "Effort", "Style", "Your note", "Show reasoning summary", "Chat history", "Keep chat history", "Delete chats older than",
                    "Saved chats", "Live Translate", "Translate to", "Ask before sending from Circle to Search", "Ask before sending live captions",
                    "Sidebar", "GIFs", "KLIPY app key", "Content filter", "Anime", "Show Anime tab", "Allow explicit results", "Overlay", "Gaming overlays",
                ],
            ),
            ("assistant", &["Model on this computer", "Requests", "Let the assistant use tools", "Most tool calls per answer", "Assistant light", "Without a model here", "Ask before sending"]),
            ("sidebar", &["GIFs", "Content filter", "Anime", "Overlay"]),
            ("appearance", &["Circle to Search", "Edge light", "Search the web"]),
            ("notifications/digest", &["AI", "Ask before sending to a cloud model", "Local model", "Private apps"]),
            ("shortcuts", &["Voice commands", "Talk mode", "Ask the assistant the rest"]),
        ];
        for (old, labels) in OLD {
            for label in labels.iter() {
                let (page, target) = crate::resolve(old, label);
                assert!(PAGE_IDS.contains(&page.as_str()), "{old} / {label} → {page}: no such page");
                assert_eq!(target, *label);
                assert!(on_page(&page, label), "{old} / {label} → {page}: not there");
            }
            // (the page itself)
            let (page, _) = crate::resolve(old, "");
            assert!(PAGE_IDS.contains(&page.as_str()), "{old} → {page}");
        }
        // (renamed, not moved: the old link lands on its page)
        assert_eq!(crate::resolve("assistant", "Model").0, "ai/assistant");
        // every moved row's new page is one Settings builds, in the section it moved within or to
        for (old, label, new) in map::MOVED {
            assert!(PAGE_IDS.contains(new), "{old} / {label} → {new}");
            assert!(on_page(new, label), "{old} / {label} → {new}: not there");
        }
        for (old, new, _) in map::RUST_ALIASES {
            assert!(PAGE_IDS.contains(new), "{old} → {new}");
        }
    }

    #[test]
    fn search_finds_the_moved_rows_under_their_new_home() {
        let idx: Vec<Entry> = rust_entries().into_iter().map(|(page, text, detail)| Entry { page, text, detail, section: false, line: 0 }).collect();
        let found = |q: &str, page: &str| search(&idx, q).iter().any(|e| e.page == page);
        assert!(found("keep chat history", "ai/sidebar"));
        assert!(found("gaming overlays", "ai/sidebar"));
        assert!(found("klipy", "ai/sidebar") || on_page("ai/sidebar", "KLIPY app key"));
        assert!(found("translate to", "ai/writing"));
        assert!(found("live captions", "ai/writing"));
        assert!(found("reads pictures", "ai/models"));
        assert!(found("your models", "ai/models"));
        assert!(found("download a model", "ai/models"));
        assert!(found("most tool calls per answer", "ai/assistant"));
        // (the wake word is a talk mode now: voice2)
        assert!(found("talk mode", "ai/assistant") && found("talk mode", "shortcuts") && found("talk mode", "ai/voice"));
        assert!(found("speech recognition", "ai/voice") && found("chimes", "ai/voice"));
        assert!(found("search the web", "ai/circle"));
        assert!(!idx.iter().any(|e| e.page == "appearance" && e.text == "Search the web"));
        assert!(found("edge light", "appearance"));
        assert!(found("password managers", "ai/privacy"));
        assert!(found("ask before sending to a cloud model", "ai/privacy"));
        assert!(found("text actions", "ai/writing"));
        // (a section by its new group's place: Automations is a section of its own still)
        let r = search(&idx, "automations");
        assert!(r.iter().any(|e| e.section && e.page == "automations"));
        // (the Assistant section is gone: its page is in AI & Sidebar)
        assert!(map::section("assistant").is_none());
        assert_eq!(map::section_of("ai/assistant").unwrap().name, "AI & Sidebar");
    }
}
