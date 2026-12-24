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
