//! The "about" page group: Software Update (update.qml; its sub-pages
//! Options, Go back and Snapshots are Rust only), About (about.qml)
//! and its subpages Back up and restore (Rust only: backup.rs), Report a Bug
//! (about-bugreport.qml) and Login Items (about-loginitems.qml) (System health
//! is part of System → Health now: health.rs builds its services part).
//! (Shortcut and gesture import and export is input/importexport.rs; the
//! Google page builds its own Drive rows.) Its own views:
//! ui/settings-about.slint. What only the QML
//! shell knows and does goes through shell/modules/settings/RustBridgeAbout.qml
//! (`cx.feed["about"]`, `cx.ask("about", …)`): the updater, the root helper,
//! pacman, the health checks, the bug report service, rclone, Keymap.

pub mod about;
pub mod backup;
pub mod bugreport;
pub mod health;
pub mod loginitems;
pub mod snapshots;
pub mod sysinfo;
pub mod update;
pub mod version;

use super::super::model::{Block, Ctx, Kind, Page};
use serde_json::Value;

/// Build `page` if it's one of this group's; false when it isn't
pub fn build(page: &str, cx: &mut Ctx, p: &mut Page) -> bool {
    match page {
        "update" => update::page(cx, p),
        "update/options" => update::options(cx, p),
        "update/back" => update::back(cx, p),
        "update/snapshots" => snapshots::page(cx, p),
        "about" => about::page(cx, p),
        "about/backup" => backup::page(cx, p),
        "about/bugreport" => bugreport::page(cx, p),
        "about/loginitems" => loginitems::page(cx, p),
        _ => return false,
    }
    finish(p);
    true
}

/// What the shell says for this group (RustBridgeAbout.qml's feed)
pub fn feed<'a>(cx: &Ctx<'a>) -> &'a Value {
    let f: &'a Value = cx.feed;
    &f["about"]
}

/// A string from the feed ("" when missing)
pub fn s(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Null => String::new(),
        v => v.to_string(),
    }
}

pub fn b(v: &Value) -> bool {
    v.as_bool().unwrap_or(false)
}

pub fn n(v: &Value) -> i64 {
    v.as_f64().unwrap_or(0.0) as i64
}

pub fn strings(v: &Value) -> Vec<String> {
    v.as_array().map(|a| a.iter().map(s).collect()).unwrap_or_default()
}

/// What a toast's Undo does (an action made outside `cx.on`)
pub fn action(f: impl Fn(&mut Ctx, &super::super::model::Arg) + 'static) -> super::super::model::Action {
    std::rc::Rc::new(f)
}

/// "3 packages", "1 package"
pub fn plural(n: i64, word: &str) -> String {
    format!("{n} {word}{}", if n == 1 { "" } else { "s" })
}

/// Material: a custom row draws its own tile, its corners round at the
/// group's ends (Group.qml's tiles): `from` 1 first, `to` 1 last
pub fn tile(b: &mut Block) {
    let n = b.rows.len();
    for (i, r) in b.rows.iter_mut().enumerate() {
        if r.kind == Kind::Custom && r.group == "about" {
            r.from = if i == 0 { 1.0 } else { 0.0 };
            r.to = if i + 1 == n { 1.0 } else { 0.0 };
        }
    }
}

/// Every group's custom rows told where they sit (call once a page is built)
pub fn finish(p: &mut Page) {
    for b in p.blocks.iter_mut() {
        tile(b);
    }
}


fn rgb(hex: &str) -> [u8; 3] {
    let h = hex.trim_start_matches('#');
    let n = u32::from_str_radix(h.get(..6).unwrap_or("808080"), 16).unwrap_or(0x808080);
    [(n >> 16) as u8, (n >> 8) as u8, n as u8]
}

/// An app's icon as AppIcon.qml draws it in this look (the icon style and
/// tile), `px` pixels; read once (the icon theme: the "icons" service)
pub fn app_icon(cx: &mut Ctx, names: &[&str], px: u32) -> Option<slint::Image> {
    cx.want("icons");
    let shell = cx.shell;
    let icons = shell.get::<crate::services::icons::Icons>()?;
    let path = icons.path(names, &[])?;
    let accent = rgb(&shell.look.accent);
    let themed = if cx.material {
        // (the scheme worked out once per seed: this runs for every icon on
        // every build of the page)
        thread_local! {
            static THEMED: std::cell::RefCell<Option<(String, ([u8; 3], [u8; 3]))>> = const { std::cell::RefCell::new(None) };
        }
        let key = format!("{}|{}|{}", shell.look.seed, cx.dark, shell.look.style);
        THEMED.with(|t| {
            let mut t = t.borrow_mut();
            if let Some((k, v)) = t.as_ref() {
                if *k == key {
                    return *v;
                }
            }
            let roles = crate::theme::material_roles(&shell.look.seed, cx.dark, &shell.look.style);
            let r = |k: &str| rgb(roles.iter().find(|(n, _)| n == k).map_or("#6750A4", |(_, v)| v.as_str()));
            let v = (r("primaryContainer"), r("onPrimaryContainer"));
            *t = Some((key, v));
            v
        })
    } else {
        ([0, 0, 0], [0, 0, 0])
    };
    let style = crate::appicon::Style::from_settings(&shell.cfg, cx.material, cx.dark, accent, themed);
    // (drawn off the UI thread: a page of apps waited for every icon before)
    cx.icon(&path, px, style)
}

/// The home folder written as ~
pub fn tilde(path: &str) -> String {
    tilde_in(path, &std::env::var("HOME").unwrap_or_default())
}

/// `path` with `home` as "~" only when it is the home folder or inside it
/// (with HOME=/home/sam, /home/samantha stays as it is)
pub fn tilde_in(path: &str, home: &str) -> String {
    let home = home.trim_end_matches('/');
    if home.is_empty() {
        return path.to_string();
    }
    match path.strip_prefix(home) {
        Some(rest) if rest.is_empty() || rest.starts_with('/') => format!("~{rest}"),
        _ => path.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_home_folder_becomes_a_tilde() {
        assert_eq!(tilde_in("/home/sam/x", "/home/sam"), "~/x");
        assert_eq!(tilde_in("/home/sam", "/home/sam"), "~");
        assert_eq!(tilde_in("/home/samantha/x", "/home/sam"), "/home/samantha/x");
        assert_eq!(tilde_in("/mnt/backup/home/sam/x", "/home/sam"), "/mnt/backup/home/sam/x");
        assert_eq!(tilde_in("/x", ""), "/x");
    }
    use crate::model::Row;

    #[test]
    fn plurals_and_tiles() {
        assert_eq!(plural(1, "package"), "1 package");
        assert_eq!(plural(3, "update"), "3 updates");
        let mut b = Block::default();
        b.row(Row::new("a"));
        b.row(Row::custom("about", "notes"));
        tile(&mut b);
        assert_eq!((b.rows[1].from, b.rows[1].to), (0.0, 1.0));
        assert_eq!(rgb("#0A84FF"), [0x0a, 0x84, 0xff]);
    }
}
