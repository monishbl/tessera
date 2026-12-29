//! Default Apps (pages/defaultapps.qml): the system's own defaults, for every
//! app (tessera_core::services::mimeapps; the browser, mail, PDFs…), then
//! what the shortcuts and the shell open. Each list offers the ones installed (Tools.has: the shell says,
//! feed.accounts.tools; else this process looks on the PATH).

use super::super::super::model::{Ctx, Page, Row};
use super::feed;
use crate::services::apps::Apps;
use serde_json::Value;
use tessera_core::services::mimeapps::{self, Role};

/// Whether a program is on the PATH
pub fn on_path(name: &str) -> bool {
    // (looked up once per program: the page is built again after every change)
    thread_local! {
        static FOUND: std::cell::RefCell<std::collections::HashMap<String, bool>> = Default::default();
    }
    FOUND.with(|m| *m.borrow_mut().entry(name.to_string()).or_insert_with(|| std::env::var_os("PATH").is_some_and(|p| std::env::split_paths(&p).any(|d| d.join(name).is_file()))))
}

/// The choices a list offers: Automatic, then the installed ones (a
/// command's first and last words are programs: "kitty -e btop" needs both
/// kitty and btop)
pub fn choices(auto: &str, all: &[&str], has: impl Fn(&str) -> bool) -> Vec<(String, String)> {
    let mut out = vec![(String::new(), auto.to_string())];
    for c in all {
        let first = c.split(' ').next().unwrap_or(c);
        let last = c.split(' ').next_back().unwrap_or(c);
        if has(first) && has(last) {
            out.push((c.to_string(), c.to_string()));
        }
    }
    out
}

/// (`keys`: the shortcut's usual ones; its id is the role's, `key`)
fn row(cx: &mut Ctx, label: &str, keys: &str, key: &str, auto: &str, all: &[&str]) -> Row {
    let f = feed(cx);
    let told: Option<Vec<String>> = f["tools"].as_array().map(|a| a.iter().filter_map(|x| x.as_str().map(str::to_string)).collect());
    let list = choices(auto, all, |p| match &told {
        Some(t) => t.iter().any(|x| x == p),
        None => on_path(p),
    });
    let path = format!("defaultApps.{key}");
    let cur = cx.s(&path);
    let index = list.iter().position(|(v, _)| *v == cur).map_or(-1, |i| i as i32);
    let labels: Vec<String> = list.iter().map(|c| c.1.clone()).collect();
    let pick = cx.pick_values(&path, list.into_iter().map(|c| Value::from(c.0)).collect());
    // (a value no longer installed shows as itself, as Dropdown's label does)
    let keys = super::super::input::keymap::said(cx, key, keys);
    let mut r = Row::new(label).detail(keys).choice(&labels, index, pick).width(220.0);
    if index < 0 {
        r = r.placeholder(cur);
    }
    r
}

/// The app every link or file of this kind opens in, for the whole system.
/// Nothing is written until one is chosen
fn system_row(cx: &mut Ctx, row: Row, role: Role) -> Row {
    let Some(apps) = cx.shell.get::<Apps>() else { return row.choice(&[], -1, String::new()).placeholder("Looking…").width(220.0).enabled(false) };
    let list = mimeapps::choices(apps, role);
    let cur = mimeapps::current(&mimeapps::read(), apps, role);
    let index = cur.as_ref().and_then(|c| list.iter().position(|(id, _)| id == c)).map_or(-1, |i| i as i32);
    // (chosen by hand for an app that doesn't say it opens these: its name)
    let shown = match &cur {
        Some(id) => apps.by_id(id).map_or_else(|| id.clone(), |e| e.name.clone()),
        None if list.is_empty() => "None installed".into(),
        None => "Not chosen".into(),
    };
    let labels: Vec<String> = list.iter().map(|c| c.1.clone()).collect();
    let none = list.is_empty();
    let pick = cx.on(move |cx, a| {
        let entry = usize::try_from(a.i).ok().and_then(|i| list.get(i)).and_then(|(id, _)| cx.shell.get::<Apps>()?.by_id(id).cloned());
        let Some(e) = entry else { return };
        match mimeapps::set(&e, role) {
            // (one choice: the shortcut and the shell follow the system's)
            Ok(()) if role == Role::Browser => cx.set("defaultApps.browser", ""),
            Ok(()) => {}
            Err(x) => cx.toast(format!("Couldn't save the choice: {x}"), None),
        }
    });
    row.choice(&labels, index, pick).placeholder(shown).width(220.0).enabled(!none)
}

/// What the browser row says: a browser chosen for the shell alone, from
/// before one choice did it all (24 Dec), is still the shortcut's
fn browser_detail(keys: &str, own: &str) -> String {
    if own.is_empty() {
        format!("Links in every app, and {keys}")
    } else {
        format!("Links in other apps. {keys} still opens {own}; choosing here changes both")
    }
}

/// Tessera's quick-look browser (tessera-web): its history and website
/// data, cleared (tessera_core::settings::web_dirs; the bar's menu does the
/// same). Where links open and Wi-Fi sign-in pages: "Open links from Tessera
/// in" above and Settings → Network.
fn web(cx: &mut Ctx, p: &mut Page) {
    let clear = cx.on(|cx, _| {
        if !cx.confirmed("webClear", "Choose Clear again to remove the quick-look browser's history, cookies and website data") {
            return;
        }
        let all = tessera_core::settings::web_dirs().iter().all(|d| !d.exists() || std::fs::remove_dir_all(d).is_ok());
        cx.toast(if all { "History and website data cleared" } else { "Some website data couldn't be cleared" }, None);
    });
    let g = p.group("Quick-look browser");
    g.footer("Its history stays on this computer and is never sent anywhere.");
    g.row(Row::new("Clear history and website data").button("Clear", clear).danger());
}

/// Search on the web (tessera_core::weblink::search): the engine every
/// web search of Tessera's goes to (`search.engine`, Google unless
/// changed), and Search's live web results under yours (`search.webResults`, on)
pub fn engine_index(v: &Value) -> i32 {
    let e = v.as_str().unwrap_or("google");
    tessera_core::weblink::search::ENGINES.iter().position(|x| x.0 == e).map_or(0, |i| i as i32)
}

fn search(cx: &mut Ctx, p: &mut Page) {
    use tessera_core::weblink::search::{name, ENGINES};
    let cur = engine_index(&cx.get("search.engine"));
    let values: Vec<&str> = ENGINES.iter().map(|x| x.0).collect();
    let pick = cx.pick("search.engine", &values);
    let labels: Vec<String> = ENGINES.iter().map(|x| x.1.to_string()).collect();
    let engine = ENGINES.get(cur.max(0) as usize).map_or("google", |x| x.0);
    // (on unless turned off: read with its default, search.webResults)
    let live = cx.get("search.webResults").as_bool().unwrap_or(true);
    let flip = cx.on(move |cx, _| cx.set("search.webResults", !live));
    let g = p.group("Search");
    g.footer(format!("Web results in Search send what you type to {} after a short pause in typing. Paths, commands and sums never leave this computer.", name(engine)));
    g.row(Row::new("Search engine").detail("Search, the quick-look browser, selected text and AI links").choice(&labels, cur, pick).width(220.0));
    g.row(Row::new("Web results in Search").detail("The top of the results page, under your apps and files").switch(live, flip));
    let pins = cx.get("search.pins").as_bool().unwrap_or(true);
    let flip_pins = cx.on(move |cx, _| cx.set("search.pins", !pins));
    g.row(Row::new("Pinned apps and spaces").detail("In Search before you type, and in the Overview. Ctrl+P pins or unpins an app; your Dock's apps until you change them").switch(pins, flip_pins));
    // Search extensions (tessera_core::search_ext): your programs, when there are any
    let ext = cx.get("search.extensions").as_bool().unwrap_or(true);
    let flip_ext = cx.on(move |cx, _| cx.set("search.extensions", !ext));
    let n = cx.once("search.extPrograms", || Value::from(tessera_core::search_ext::programs().len())).as_u64().unwrap_or(0);
    g.row(Row::new("Search extensions").detail(extensions_detail(n)).switch(ext, flip_ext));
}

/// What the Search extensions row says: how many of your programs run
pub fn extensions_detail(n: u64) -> String {
    match n {
        0 => "Results from your own programs in ~/.config/tessera/spotlight.d; there are none yet".into(),
        1 => "Results from 1 program in ~/.config/tessera/spotlight.d".into(),
        n => format!("Results from {n} programs in ~/.config/tessera/spotlight.d"),
    }
}

/// What an entry of `search.indexFolders` is called, and where it is
pub fn folder_name(entry: &str, home: &str) -> (String, String) {
    let at = tessera_core::search_index::folder_of(entry).map(|p| tessera_core::rank::home_short(&p.to_string_lossy(), home)).unwrap_or_default();
    let name = match entry {
        "xdg:documents" => "Documents".to_string(),
        "xdg:downloads" => "Downloads".to_string(),
        "xdg:desktop" => "Desktop".to_string(),
        "xdg:screenshots" => "Screenshots".to_string(),
        e => e.trim_end_matches('/').rsplit('/').next().unwrap_or(e).to_string(),
    };
    (name, at)
}

/// The list with a folder added; None: it's there already, or it's all of
/// the home folder or the disk
pub fn with_folder(list: &[String], path: &str, home: &str) -> Option<Vec<String>> {
    let p = path.trim().trim_end_matches('/');
    let is = |e: &String| tessera_core::search_index::folder_of(e).is_some_and(|x| x == std::path::Path::new(p));
    if !p.starts_with('/') || p == home.trim_end_matches('/') || list.iter().any(is) {
        return None;
    }
    let usual = tessera_core::search_index::USUAL.iter().map(|s| s.to_string()).find(|e| is(e));
    Some(list.iter().cloned().chain([usual.unwrap_or_else(|| p.to_string())]).collect())
}

/// What the index holds, in words (the shell state's `fileIndex`)
pub fn holds(s: &Value) -> String {
    let n = |k: &str| s[k].as_i64().unwrap_or(0);
    match s["error"].as_str() {
        Some("sqlite") => return "Can't be made: Python's SQLite is missing. Install the sqlite package, then restart the shell.".into(),
        Some(_) => return "Can't be made just now (is the disk full?). It's tried again when the shell starts.".into(),
        None => {}
    }
    if s["files"].is_null() {
        return if s["running"] == true { "Looking at your files…" } else { "Nothing yet. Your files are looked at about a minute after the shell starts." }.into();
    }
    let files = |k: i64| if k == 1 { "1 file".to_string() } else { format!("{k} files") };
    let mut out = format!("The names of {}, the text of {}, the words of {}; {:.1} MB", files(n("files")), n("read"), if n("shots") == 1 { "1 screenshot".into() } else { format!("{} screenshots", n("shots")) }, n("bytes") as f64 / 1e6);
    if s["full"] == true {
        out += ". It's as big as it may get: newer files by name only";
    } else if n("left") > 0 {
        out += &format!(". {} still to read{}", files(n("left")), if s["held"] == true { ", paused to save power or heat" } else { "" });
    }
    if s["pdf"] == false {
        out += ". For the text in PDFs, install poppler";
    }
    out
}

/// Search inside my files (24 Dec; tessera_core::search_index, the host's
/// localindex.rs): the switch, the folders, what the index holds, and
/// deleting it
fn files(cx: &mut Ctx, p: &mut Page) {
    use tessera_core::search_index as ix;
    let home = std::env::var("HOME").unwrap_or_default();
    // (on unless turned off; its folders the usual ones until changed)
    let live = cx.get("search.index").as_bool().unwrap_or(true);
    let cfg = serde_json::json!({"search": {"indexFolders": cx.get("search.indexFolders")}});
    let list = ix::entries(&cfg);
    let state = cx.shell.get::<tessera_core::services::bridge::ShellState>().map(|s| s.get("fileIndex").clone()).unwrap_or(Value::Null);
    let flip = cx.on(move |cx, _| cx.set("search.index", !live));
    let mut rows = Vec::new();
    for e in &list {
        let (name, at) = folder_name(e, &home);
        let (e, all) = (e.clone(), list.clone());
        let off = cx.on(move |cx, _| cx.set("search.indexFolders", Value::from(all.iter().filter(|x| **x != e).cloned().collect::<Vec<_>>())));
        rows.push(Row::new(name).detail(at).visible(live).button("Remove", off));
    }
    let (all, h) = (list.clone(), home.clone());
    let add = cx.on(move |cx, a| {
        if a.i == 1 {
            match with_folder(&all, &a.s, &h) {
                Some(l) => cx.set("search.indexFolders", Value::from(l)),
                None => cx.toast("Choose a folder inside your home folder or on a drive that isn't in the list yet", None),
            }
        } else {
            cx.choose_file(&a.id, true, "Choose a folder to search in", &h, "");
        }
    });
    let delete = cx.on(|cx, _| {
        if cx.confirmed("indexDelete", "Press Delete again to delete the index. Your files aren't touched.") {
            crate::shell::ask("index.delete", serde_json::json!([]));
        }
    });
    let g = p.group("Search inside your files");
    g.footer("The index stays on this computer, for you alone, and is never sent to the AI. Hidden files, keys, password files, code builds and network drives are left out. What you copied is searched from the clipboard history while Search is open and isn't kept in the index. Turning this off deletes the index.");
    g.row(Row::new("Search inside my files").detail("Finds documents, screenshots and copied text by the words in them: “pdf last week”, “screenshot invoice”, “copied yesterday”").switch(live, flip));
    for r in rows {
        g.row(r);
    }
    g.row(Row::new("Add a folder").visible(live).button("Choose folder…", add));
    let empty = state["files"].is_null();
    g.row(Row::new("What the index holds").detail(holds(&state)).visible(live).button("Delete the index", delete).danger().enabled(!empty));
}

/// "Open links from Tessera in" (`apps.webLinks`): Tessera's quick-look
/// browser, tessera-web (the default), or your browser (tessera_core::weblink)
pub fn web_links_index(v: &Value) -> i32 {
    if v.as_str() == Some("browser") {
        1
    } else {
        0
    }
}

fn web_links_row(cx: &mut Ctx) -> Row {
    let cur = web_links_index(&cx.get("apps.webLinks"));
    let pick = cx.pick("apps.webLinks", &["tessera", "browser"]);
    let labels = vec!["Tessera's quick-look browser".to_string(), "Your browser".to_string()];
    Row::new("Open links from Tessera in").detail("Links in notifications, AI answers, Search and menus").choice(&labels, cur, pick).width(220.0)
}

pub fn page(cx: &mut Ctx, p: &mut Page) {
    cx.want("apps");
    let keys = super::super::input::keymap::said(cx, "browser", "SUPER W");
    let own = cx.s("defaultApps.browser");
    let rows = vec![
        system_row(cx, Row::new("Web browser").detail(browser_detail(&keys, &own)), Role::Browser),
        system_row(cx, Row::new("Mail").detail("Mail links and saved messages"), Role::Mail),
        system_row(cx, Row::new("PDFs"), Role::Pdf),
        system_row(cx, Row::new("Pictures"), Role::Pictures),
        system_row(cx, Row::new("Videos"), Role::Videos),
        system_row(cx, Row::new("Music"), Role::Music),
    ];
    let g = p.group("Every app");
    g.footer("What opens links and files, wherever you click them. The Files app is set in Desktop & Widgets.");
    for r in rows {
        g.row(r);
    }
    let rows = vec![
        row(cx, "Terminal", "SUPER Return", "terminal", "Automatic", &["kitty", "foot", "alacritty", "wezterm", "ghostty", "konsole", "gnome-terminal", "kgx", "ptyxis", "xfce4-terminal", "xterm"]),
        web_links_row(cx),
        row(cx, "Code editor", "SUPER C", "code", "Automatic", &["code", "codium", "zed", "cursor", "windsurf"]),
        row(cx, "Text editor", "SUPER X", "text", "Automatic", &["gnome-text-editor", "kate", "mousepad"]),
    ];
    let g = p.group("Shortcuts");
    g.footer("Used by keyboard shortcuts and the shell. Automatic picks the first one installed.");
    for r in rows {
        g.row(r);
    }
    search(cx, p);
    files(cx, p);
    web(cx, p);
    p.more(cx);
    let rows = vec![
        row(cx, "Volume mixer", "CTRL SUPER V", "mixer", "Automatic", &["pavucontrol", "pavucontrol-qt"]),
        row(cx, "Task manager", "CTRL SHIFT Escape", "tasks", "Automatic", &["gnome-system-monitor", "plasma-systemmonitor", "kitty -e btop", "kitty -e htop"]),
    ];
    let g = p.group("Default apps");
    for r in rows {
        g.row(r);
    }
    p.end_more();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn search_extensions_counted() {
        assert!(extensions_detail(0).ends_with("there are none yet"));
        assert_eq!(extensions_detail(1), "Results from 1 program in ~/.config/tessera/spotlight.d");
        assert_eq!(extensions_detail(3), "Results from 3 programs in ~/.config/tessera/spotlight.d");
    }

    #[test]
    fn the_folders_searched() {
        let list = vec!["xdg:documents".to_string(), "/srv/papers".to_string()];
        assert_eq!(folder_name("/srv/papers", "/home/u"), ("papers".into(), "/srv/papers".into()));
        assert_eq!(folder_name("xdg:documents", "/home/u").0, "Documents");
        assert_eq!(with_folder(&list, "/srv/more/", "/home/u").unwrap().last().unwrap(), "/srv/more");
        for p in ["/srv/papers/", "/home/u", "/", "", "relative"] {
            assert_eq!(with_folder(&list, p, "/home/u"), None, "{p}");
        }
        // one of the usual folders put back keeps its name in every language
        let d = tessera_core::search_index::folder_of("xdg:downloads").unwrap();
        assert_eq!(with_folder(&list, &d.to_string_lossy(), "/home/u").unwrap()[2], "xdg:downloads");
    }

    #[test]
    fn what_the_index_holds() {
        use serde_json::json;
        assert!(holds(&Value::Null).starts_with("Nothing yet"));
        assert!(holds(&json!({"running": true})).starts_with("Looking"));
        assert!(holds(&json!({"error": "sqlite"})).contains("sqlite package"));
        assert_eq!(holds(&json!({"files": 1, "read": 1, "shots": 2, "bytes": 1_500_000, "left": 0, "pdf": true})), "The names of 1 file, the text of 1, the words of 2 screenshots; 1.5 MB");
        assert!(holds(&json!({"files": 9, "left": 3, "held": true})).ends_with("3 files still to read, paused to save power or heat"));
    }

    #[test]
    fn a_browser_chosen_before_is_said_until_you_choose_again() {
        assert_eq!(browser_detail("Super W", ""), "Links in every app, and Super W");
        assert!(browser_detail("Super W", "firefox").contains("Super W still opens firefox"));
    }

    #[test]
    fn only_installed_ones_are_offered() {
        let c = choices("Automatic", &["kitty", "foot", "kitty -e btop"], |p| p == "kitty" || p == "btop");
        assert_eq!(c.iter().map(|x| x.0.as_str()).collect::<Vec<_>>(), ["", "kitty", "kitty -e btop"]);
        // (btop without kitty: not offered)
        let c = choices("Automatic", &["foot", "kitty -e btop"], |p| p == "foot" || p == "btop");
        assert_eq!(c.iter().map(|x| x.0.as_str()).collect::<Vec<_>>(), ["", "foot"]);
        assert_eq!(c[0].1, "Automatic");
    }

    #[test]
    fn the_search_engine_shown() {
        assert_eq!(engine_index(&Value::Null), 0);
        assert_eq!(engine_index(&Value::from("google")), 0);
        assert_eq!(engine_index(&Value::from("duckduckgo")), 1);
        assert_eq!(engine_index(&Value::from("startpage")), 4);
        assert_eq!(engine_index(&Value::from("nonsense")), 0);
    }

    #[test]
    fn links_open_in_tessera_unless_you_chose_your_browser() {
        assert_eq!(web_links_index(&Value::Null), 0);
        assert_eq!(web_links_index(&Value::from("tessera")), 0);
        assert_eq!(web_links_index(&Value::from("browser")), 1);
    }
}
