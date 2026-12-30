//! The bar's own menus, as shell/modules/menubar/Menus.qml lists them: the
//! system menu, the active app's menu, the Window menu, a tray item's menu
//! (dbusmenu, submenus drilling down in place as BarMenu.qml does), and a
//! space's right-click menu (Workspaces.qml). Rows are data; mod.rs draws
//! them (menubar.slint's Menu) and runs their actions.

use crate::services::hypr::Client;
use crate::services::tray::MenuNode;

#[derive(Clone, Debug, Default, PartialEq)]
pub enum Action {
    #[default]
    None,
    /// `rustui act <what> <arg>`: the QML shell does it (RustBridge.qml)
    Act(&'static str, String),
    /// another of the shell's IPC targets (`tiling snap left`)
    Ipc(Vec<String>),
    /// a Hyprland dispatch
    Dispatch(String),
    /// a tray menu's entry (dbusmenu id), or its submenu
    Tray(i32),
    TraySub(i32),
    /// a tray submenu's "‹ parent" row: one level up (audit #30)
    TrayBack,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Tile {
    /// x, y, w, h as fractions of the screen (Tiling.layouts)
    pub frac: [f32; 4],
    pub label: String,
    pub action: Action,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Row {
    pub text: String,
    pub shortcut: String,
    pub separator: bool,
    pub header: bool,
    /// None: not checkable
    pub checked: Option<bool>,
    pub enabled: bool,
    pub tiles: Vec<Tile>,
    /// stays open when chosen (a tray submenu)
    pub keep_open: bool,
    pub action: Action,
}

impl Default for Row {
    fn default() -> Self {
        Row { text: String::new(), shortcut: String::new(), separator: false, header: false, checked: None, enabled: true, tiles: Vec::new(), keep_open: false, action: Action::None }
    }
}

fn item(text: impl Into<String>, action: Action) -> Row {
    Row { text: text.into(), action, ..Default::default() }
}
fn sep() -> Row {
    Row { separator: true, ..Default::default() }
}
fn header(text: &str) -> Row {
    Row { text: text.into(), header: true, ..Default::default() }
}

/// How shortcuts are written (KeyNames.qml): appearance.keySymbols, or
/// "auto": mac with the command icon, linux otherwise
pub fn key_style(cfg: &serde_json::Value) -> &'static str {
    tessera_core::keynames::style(cfg)
}

/// "SUPER CTRL F" → "⌃⌘F" | "Win+Ctrl+F" | "Super+Ctrl+F"
pub fn combo(spec: &str, style: &str) -> String {
    let name = |k: &str| -> String {
        let up = k.to_uppercase();
        let up = tessera_core::mainkey::now().marked(&up).to_string();
        let t: &[(&str, &str)] = match style {
            "mac" => &[("SUPER", "⌘"), ("CAPS", "⇪"), ("CTRL", "⌃"), ("ALT", "⌥"), ("SHIFT", "⇧"), ("ESCAPE", "⎋"), ("RETURN", "↩"), ("TAB", "⇥"), ("SPACE", "Space")],
            "windows" => &[("SUPER", "Win"), ("CAPS", "Caps Lock"), ("CTRL", "Ctrl"), ("ALT", "Alt"), ("SHIFT", "Shift"), ("ESCAPE", "Esc"), ("RETURN", "Enter"), ("TAB", "Tab"), ("SPACE", "Space")],
            _ => &[("SUPER", "Super"), ("CAPS", "Caps Lock"), ("CTRL", "Ctrl"), ("ALT", "Alt"), ("SHIFT", "Shift"), ("ESCAPE", "Esc"), ("RETURN", "Enter"), ("TAB", "Tab"), ("SPACE", "Space")],
        };
        t.iter().find(|(a, _)| *a == up).map(|(_, b)| b.to_string()).unwrap_or_else(|| if k.chars().count() == 1 { up } else { k.to_string() })
    };
    let keys = tessera_core::mainkey::pressed(spec);
    let keys: Vec<&str> = keys.iter().map(String::as_str).collect();
    let mods = ["CTRL", "ALT", "SHIFT", "SUPER"];
    let order: &[&str] = if style == "mac" { &mods } else { &["SUPER", "CTRL", "ALT", "SHIFT"] };
    let mut out: Vec<String> = order.iter().filter(|m| keys.iter().any(|k| k.eq_ignore_ascii_case(m))).map(|m| name(m)).collect();
    out.extend(keys.iter().filter(|k| !mods.iter().any(|m| k.eq_ignore_ascii_case(m))).map(|k| name(k)));
    out.join(if style == "mac" { "" } else { "+" })
}

pub fn system(screen: &str, updates: i32, user: &str, style: &str) -> Vec<Row> {
    let plural = |n: i32, one: &str, many: &str| if n == 1 { format!("{n} {one}") } else { format!("{n} {many}") };
    let mut v = vec![
        item("About this computer", Action::Act("about", screen.into())),
        sep(),
        Row { shortcut: if updates > 0 { plural(updates, "update", "updates") } else { String::new() }, ..item("System Settings…", Action::Act("settings", String::new())) },
    ];
    if updates > 0 {
        v.push(item(format!("Install {}…", plural(updates, "update", "updates")), Action::Act("installUpdates", String::new())));
    }
    v.extend([
        sep(),
        // Duplicated bars or a stuck shell: restarts only the shell, apps keep running
        Row { shortcut: combo("SUPER CTRL Escape", style), ..item("Repair shell", Action::Act("repairShell", String::new())) },
        sep(),
        item("Sleep", Action::Act("power", "sleep".into())),
        item("Restart…", Action::Act("session", screen.into())),
        item("Shut down…", Action::Act("session", screen.into())),
        sep(),
        item("Lock screen", Action::Act("power", "lock".into())),
        item(format!("Log out {user}…"), Action::Act("session", screen.into())),
    ]);
    v
}

/// `entry`: the active app's desktop entry id ("" none); `class`: its window's
pub fn app(name: &str, entry: &str, class: &str) -> Vec<Row> {
    // The desktop in front (no app): its own actions, not "New Desktop
    // Window" and "Quit Desktop" greyed out (a menu of dead rows reads as broken)
    if entry.is_empty() && class.is_empty() {
        let ipc = |a: &[&str]| Action::Ipc(a.iter().map(|s| s.to_string()).collect());
        return vec![
            item("Change wallpaper…", ipc(&["panels", "settings", "wallpaper"])),
            item("Edit widgets…", ipc(&["panels", "widgets", "true"])),
        ];
    }
    vec![
        Row { enabled: !entry.is_empty(), ..item(format!("New {name} window"), Action::Act("launch", entry.into())) },
        sep(),
        Row { enabled: !class.is_empty(), ..item(format!("Quit {name}"), Action::Act("quit", class.into())) },
    ]
}

/// Beside Quit while the app's window is still up after it (it may be asking something)
pub fn force_quit(name: &str, class: &str) -> Row {
    item(format!("Force quit {name} (unsaved work is lost)"), Action::Act("forceQuit", class.into()))
}

/// Tiling.layouts' fractions, by name
pub fn layout(name: &str) -> ([f32; 4], &'static str) {
    match name {
        "left" => ([0.0, 0.0, 0.5, 1.0], "Left"),
        "right" => ([0.5, 0.0, 0.5, 1.0], "Right"),
        "top" => ([0.0, 0.0, 1.0, 0.5], "Top"),
        "bottom" => ([0.0, 0.5, 1.0, 0.5], "Bottom"),
        "topLeft" => ([0.0, 0.0, 0.5, 0.5], "Top left"),
        "topRight" => ([0.5, 0.0, 0.5, 0.5], "Top right"),
        "bottomLeft" => ([0.0, 0.5, 0.5, 0.5], "Bottom left"),
        "bottomRight" => ([0.5, 0.5, 0.5, 0.5], "Bottom right"),
        "leftThird" => ([0.0, 0.0, 1.0 / 3.0, 1.0], "Left third"),
        "centerThird" => ([1.0 / 3.0, 0.0, 1.0 / 3.0, 1.0], "Center third"),
        "rightThird" => ([2.0 / 3.0, 0.0, 1.0 / 3.0, 1.0], "Right third"),
        "leftTwoThirds" => ([0.0, 0.0, 2.0 / 3.0, 1.0], "Left two thirds"),
        _ => ([0.0, 0.0, 1.0, 1.0], "Fill"),
    }
}

/// "Move to Space 2" is the space the bar and Super+2 call 2: the host counts
/// (spaces sendTo), so gaps, an unplugged display's spaces and one sequence
/// across displays come out the same (24 Dec; it sent to the display's id 2)
pub fn window(win: &Client, style: &str) -> Vec<Row> {
    let has = !win.address.is_empty() && !win.class.is_empty();
    let addr = if win.address.starts_with("0x") { win.address.clone() } else { format!("0x{}", win.address) };
    let act = |name: &str, args: &str| Action::Dispatch(format!("hl.dsp.window.{name}({{ {args}{}window = \"address:{addr}\" }})", if args.is_empty() { "" } else { ", " }));
    let grouped = win.grouped.len() > 1;
    let tiles = |names: &[&str]| Row {
        tiles: names
            .iter()
            .map(|n| {
                let (frac, label) = layout(n);
                Tile { frac, label: label.into(), action: Action::Ipc(vec!["tiling".into(), "snap".into(), n.to_string()]) }
            })
            .collect(),
        ..Default::default()
    };
    let snap = |n: &str| Action::Ipc(vec!["tiling".into(), "snap".into(), n.into()]);
    let to_space = |n: i32| Action::Ipc(vec!["spaces".into(), "sendTo".into(), addr.clone(), n.to_string()]);
    let en = |r: Row, on: bool| Row { enabled: on, ..r };
    vec![
        // (the keys are keymap.json's; three said another shortcut's, 24 Dec)
        en(Row { shortcut: combo("SUPER M", style), ..item("Minimize", act("move", "workspace = \"special:minimized\", follow = false")) }, has),
        en(Row { checked: Some(win.floating), ..item("Float", act("float", "action = \"toggle\"")) }, has),
        en(Row { checked: Some(win.pinned), ..item("Keep on all spaces", act("pin", "action = \"toggle\"")) }, has && win.floating),
        en(
            Row {
                shortcut: combo("SUPER ALT T", style),
                ..item(if grouped { "Move tab to new window" } else { "Merge into tabs" }, if grouped { Action::Dispatch("hl.dsp.window.move({ out_of_group = true })".into()) } else { Action::Act("mergeTabs", String::new()) })
            },
            has,
        ),
        en(Row { shortcut: combo("SUPER SHIFT F2", style), ..item("Name this window…", Action::Ipc(vec!["names".into(), "ask".into()])) }, has),
        // (no tick: nothing here knows whether the window is in PiP)
        en(Row { shortcut: combo("SUPER ALT P", style), ..item("Picture in Picture", Action::Ipc(vec!["tiling".into(), "pip".into()])) }, has),
        sep(),
        header("Move & resize"),
        tiles(&["left", "right", "top", "bottom"]),
        tiles(&["topLeft", "topRight", "bottomLeft", "bottomRight"]),
        tiles(&["leftThird", "centerThird", "rightThird", "leftTwoThirds"]),
        en(Row { shortcut: combo("SUPER CTRL F", style), ..item("Fill", snap("fill")) }, has),
        en(Row { shortcut: combo("SUPER CTRL C", style), ..item("Center", snap("center")) }, has),
        en(Row { shortcut: combo("SUPER CTRL Backspace", style), ..item("Return to previous size", Action::Ipc(vec!["tiling".into(), "restore".into()])) }, has),
        header("Arrange"),
        item("Left & right", Action::Ipc(vec!["tiling".into(), "arrange".into(), "leftRight".into()])),
        item("Top & bottom", Action::Ipc(vec!["tiling".into(), "arrange".into(), "topBottom".into()])),
        item("Quarters", Action::Ipc(vec!["tiling".into(), "arrange".into(), "quarters".into()])),
        // (Rust only: editor large on the left, browser right, terminal bottom right; layouts.rs)
        item("By app", Action::Ipc(vec!["tiling".into(), "arrange".into(), "smart".into()])),
        en(item("Save layout of this space", Action::Ipc(vec!["tiling".into(), "saveLayout".into()])), has),
        sep(),
        en(item("Zoom", act("fullscreen", "mode = \"maximized\", action = \"toggle\"")), has),
        en(item("Enter full screen", act("fullscreen", "mode = \"fullscreen\", action = \"toggle\"")), has),
        sep(),
        en(item("Move to Space 1", to_space(1)), has),
        en(item("Move to Space 2", to_space(2)), has),
        en(item("Move to Space 3", to_space(3)), has),
        sep(),
        en(item("Close window", act("close", "")), has),
    ]
}

/// The Window menu with "Don't place this app" (24 Dec): ticked, the app
/// opens where you are rather than on its usual space (host wm/setups.rs)
pub fn with_never_place(mut v: Vec<Row>, class: &str, not: bool) -> Vec<Row> {
    let at = v.iter().position(|r| r.separator).unwrap_or(v.len());
    v.insert(at, Row { checked: Some(not), enabled: !class.is_empty(), ..item("Don't place this app", Action::Ipc(vec!["tiling".into(), "neverPlace".into(), class.into()])) });
    v
}

/// A tray submenu's rows: a "‹ <where you came from>" row first (Left or
/// Backspace too), then its entries; there was no way back up (audit #30)
pub fn tray_in(node: &MenuNode, back_to: Option<&str>) -> Vec<Row> {
    let mut v = Vec::new();
    if let Some(to) = back_to {
        v.push(Row { text: format!("‹  {}", if to.is_empty() { "Back" } else { to }), keep_open: true, action: Action::TrayBack, ..Default::default() });
        v.push(sep());
    }
    v.extend(tray(node));
    v
}

/// A tray menu's rows before its app answers ("Loading…"), or when it
/// didn't or has nothing in it ("No menu"), so the panel is never an empty
/// box (#366)
pub fn tray_waiting(failed: bool) -> Vec<Row> {
    vec![Row { enabled: false, ..item(if failed { "No menu" } else { "Loading…" }, Action::None) }]
}

/// The rows for a tray menu's answer (`back_to`: in a submenu), "No menu"
/// when it has no entry to choose
pub fn tray_answer(node: &MenuNode, back_to: Option<&str>, failed: bool) -> Vec<Row> {
    let mut v = tray_in(node, back_to);
    if failed || !v.iter().any(|r| matches!(r.action, Action::Tray(_) | Action::TraySub(_))) {
        // (only the way back stays: separators or disabled entries alone are no menu)
        v.retain(|r| r.action == Action::TrayBack);
        if !v.is_empty() {
            v.push(sep());
        }
        v.extend(tray_waiting(true));
    }
    v
}

/// A tray menu's entries (BarMenu.trayItems): hidden ones left out,
/// submenus marked " ›" and opened in place
pub fn tray(node: &MenuNode) -> Vec<Row> {
    node.children
        .iter()
        .filter(|e| e.visible)
        .map(|e| {
            if e.separator {
                return sep();
            }
            let sub = !e.children.is_empty();
            Row {
                text: e.label.clone() + if sub { "  ›" } else { "" },
                enabled: e.enabled,
                checked: e.checked,
                keep_open: sub,
                action: if sub { Action::TraySub(e.id) } else { Action::Tray(e.id) },
                ..Default::default()
            }
        })
        .collect()
}

/// Right-click a space: move it to another display (Workspaces.openMenu)
pub fn space(id: i32, here: &str, displays: &[(String, String)]) -> Vec<Row> {
    let mut v: Vec<Row> = displays.iter().filter(|(n, _)| n != here).map(|(n, label)| item(format!("Move to {label} ({n})"), Action::Act("moveSpace", format!("{id} {n}")))).collect();
    if v.is_empty() {
        v.push(Row { enabled: false, ..item("Only one display is connected", Action::None) });
    }
    v
}

/// Material's groups (MaterialMenu): rows between separators share a
/// surfaceContainerLow block; per row, whether it starts or ends one
pub fn groups(rows: &[Row]) -> Vec<(bool, bool)> {
    let mut out = vec![(false, false); rows.len()];
    let mut start = true;
    for i in 0..rows.len() {
        if rows[i].separator {
            start = true;
            continue;
        }
        out[i].0 = start;
        start = false;
        out[i].1 = rows.get(i + 1).is_none_or(|n| n.separator);
    }
    out
}

/// The menu's width (MenuPopover: at least 220, wide enough for its rows)
/// The widest a menu gets: a 300-character label (a clipboard entry, a song
/// title) made a 2300 px panel, mostly off the screen; the row elides
/// (audit #32)
pub const MAX_WIDTH: f32 = 420.0;

pub fn width(rows: &[Row]) -> f32 {
    rows.iter()
        .map(|r| r.text.chars().count() as f32 * 7.5 + if r.shortcut.is_empty() { 0.0 } else { (r.shortcut.chars().count() as f32 * 7.5).max(36.0) + 24.0 } + 48.0)
        .fold(220.0, f32::max).min(MAX_WIDTH)
}

/// Material's menu width (MaterialMenu.qml's contentWidth: at least 232,
/// room for each row's text, shortcut and tick)
pub fn material_width(rows: &[Row]) -> f32 {
    let checks = rows.iter().any(|r| r.checked == Some(true));
    rows.iter()
        .map(|r| {
            r.text.encode_utf16().count() as f32 * 7.4
                + if r.shortcut.is_empty() { 0.0 } else { r.shortcut.encode_utf16().count() as f32 * 7.0 + 28.0 }
                + if checks { 28.0 } else { 0.0 }
                + 40.0
        })
        .fold(232.0, f32::max)
        .min(MAX_WIDTH)
}

/// Arrow keys: the next row that can be chosen, from `from` (-1: none yet);
/// a row of tiles is one too (Left/Right then move along it, #385)
pub fn step(rows: &[Row], from: i32, d: i32) -> i32 {
    let n = rows.len() as i32;
    // (nothing chosen yet: Down lands on the first row, Up on the last)
    let mut i = if from < 0 && d < 0 { n } else { from };
    for _ in 0..n {
        i = (i + d + n) % n;
        let r = &rows[i as usize];
        if !r.separator && !r.header && r.enabled {
            return i;
        }
    }
    from
}

/// Where the menu's panel sits on the screen (glass/Popover.qml): under its
/// item's left edge (Material's 4 px further left, MaterialMenu), but never
/// nearer a screen edge than the glass's shadow margin, 24
pub fn panel_x(item_x: f32, panel_w: f32, screen_w: f32, material: bool) -> f32 {
    let target = if material { item_x - 4.0 } else { item_x };
    target.min(screen_w - panel_w - 24.0).max(24.0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn material_menus_are_as_wide_as_the_qml_ones() {
        let row = |t: &str, k: &str| Row { text: t.into(), shortcut: k.into(), separator: false, header: false, checked: None, enabled: true, tiles: Vec::new(), keep_open: false, action: Action::None };
        assert_eq!(material_width(&[row("Sleep", "")]), 232.0);
        // "Repair shell" and its shortcut, as the system menu has them
        let w = material_width(&[row("Repair shell", "Super+Ctrl+Esc")]);
        assert!((w - (12.0 * 7.4 + 14.0 * 7.0 + 28.0 + 40.0)).abs() < 1e-3);
        // Glass: a long shortcut has its room ("Return to pre…" beside Super+Ctrl+Backspace)
        assert!(width(&[row("Return to previous size", "Super+Ctrl+Backspace")]) >= 370.0);
    }

    #[test]
    fn menus_keep_off_the_screen_edges() {
        // the system menu, at the bar's left: 24 in, as the QML one
        assert_eq!(panel_x(8.0, 230.0, 1920.0, false), 24.0);
        assert_eq!(panel_x(100.0, 230.0, 1920.0, false), 100.0);
        assert_eq!(panel_x(100.0, 230.0, 1920.0, true), 96.0);
        assert_eq!(panel_x(1800.0, 230.0, 1920.0, false), 1666.0);
    }

    #[test]
    fn shortcuts_in_each_style() {
        assert_eq!(combo("SUPER CTRL Escape", "linux"), "Super+Ctrl+Esc");
        assert_eq!(combo("SUPER CTRL Escape", "mac"), "⌃⌘⎋");
        assert_eq!(combo("SUPER SHIFT P", "windows"), "Win+Shift+P");
        assert_eq!(key_style(&json!({})), "linux");
        assert_eq!(key_style(&json!({"appearance": {"menuIcon": "command"}})), "mac");
        assert_eq!(key_style(&json!({"appearance": {"keySymbols": "windows", "menuIcon": "command"}})), "windows");
    }

    #[test]
    fn the_desktop_gets_its_own_app_menu() {
        let v = app("Desktop", "", "");
        let texts: Vec<&str> = v.iter().map(|r| r.text.as_str()).collect();
        assert_eq!(texts, vec!["Change wallpaper…", "Edit widgets…"]);
        assert!(v.iter().all(|r| r.enabled));
        assert_eq!(v[0].action, Action::Ipc(vec!["panels".into(), "settings".into(), "wallpaper".into()]));
        let v = app("Kitty", "kitty", "kitty");
        assert_eq!(v[0].text, "New Kitty window");
    }

    #[test]
    fn the_system_menu_as_menus_qml() {
        let v = system("DP-1", 0, "maya", "linux");
        let texts: Vec<&str> = v.iter().filter(|r| !r.separator).map(|r| r.text.as_str()).collect();
        assert_eq!(texts, vec!["About this computer", "System Settings…", "Repair shell", "Sleep", "Restart…", "Shut down…", "Lock screen", "Log out maya…"]);
        assert_eq!(v.iter().filter(|r| r.separator).count(), 4);
        let v = system("DP-1", 3, "maya", "linux");
        assert_eq!(v[2].shortcut, "3 updates");
        assert_eq!(v[3].text, "Install 3 updates…");
        assert_eq!(v[3].action, Action::Act("installUpdates", String::new()));
        assert_eq!(system("DP-1", 1, "m", "linux")[3].text, "Install 1 update…");
    }

    #[test]
    fn the_window_menu_can_leave_an_app_where_it_opens() {
        let rows = || vec![item("Minimize", Action::None), sep(), item("Close window", Action::None)];
        let v = with_never_place(rows(), "kitty", true);
        assert_eq!(v.iter().map(|r| r.text.as_str()).collect::<Vec<_>>(), vec!["Minimize", "Don't place this app", "", "Close window"]);
        assert_eq!((v[1].checked, v[1].enabled), (Some(true), true));
        assert_eq!(v[1].action, Action::Ipc(vec!["tiling".into(), "neverPlace".into(), "kitty".into()]));
        // no window: nothing to say it of
        assert!(!with_never_place(rows(), "", false)[1].enabled);
    }

    #[test]
    fn the_window_menu_acts_on_the_focused_window() {
        let w = Client { address: "55aa".into(), class: "kitty".into(), floating: true, pinned: true, ..Default::default() };
        let v = window(&w, "linux");
        assert_eq!(v[0].action, Action::Dispatch("hl.dsp.window.move({ workspace = \"special:minimized\", follow = false, window = \"address:0x55aa\" })".into()));
        assert_eq!((v[1].checked, v[2].checked, v[2].enabled), (Some(true), Some(true), true));
        assert_eq!(v[3].text, "Merge into tabs");
        assert_eq!(v.last().unwrap().action, Action::Dispatch("hl.dsp.window.close({ window = \"address:0x55aa\" })".into()));
        assert_eq!(v.iter().filter(|r| !r.tiles.is_empty()).map(|r| r.tiles.len()).sum::<usize>(), 12);
        // no window: only Arrange still works
        let v = window(&Client::default(), "linux");
        let on: Vec<&str> = v.iter().filter(|r| r.enabled && !r.separator && !r.header && r.tiles.is_empty()).map(|r| r.text.as_str()).collect();
        assert_eq!(on, vec!["Left & right", "Top & bottom", "Quarters", "By app"]);
        // in tabs: take it out
        let g = Client { grouped: vec!["a".into(), "b".into()], ..w.clone() };
        assert_eq!(window(&g, "linux")[3].text, "Move tab to new window");
        // the space called 2, on any display
        let v = window(&w, "linux");
        let m2 = v.iter().find(|r| r.text == "Move to Space 2").unwrap();
        assert_eq!(m2.action, Action::Ipc(vec!["spaces".into(), "sendTo".into(), "0x55aa".into(), "2".into()]));
        assert!(v.iter().find(|r| r.text == "Picture in Picture").unwrap().checked.is_none());
        // the arrow keys stop on the rows of tiles too (#385): from the
        // header above them, Down lands on the first row of tiles
        let head = v.iter().position(|r| r.header && r.text == "Move & resize").unwrap() as i32;
        let first = step(&v, head, 1);
        assert_eq!(v[first as usize].tiles.len(), 4);
        assert_eq!(v[step(&v, first, 1) as usize].tiles.len(), 4);
        assert_eq!(step(&v, first, -1), head - 2, "Up from the tiles: past the header and the separator");
    }

    #[test]
    fn tray_entries_and_submenus() {
        let n = MenuNode {
            children: vec![
                MenuNode { id: 1, label: "Open".into(), enabled: true, visible: true, ..Default::default() },
                MenuNode { id: 2, separator: true, visible: true, enabled: true, ..Default::default() },
                MenuNode { id: 3, label: "Hidden".into(), visible: false, enabled: true, ..Default::default() },
                MenuNode { id: 4, label: "Recent".into(), visible: true, enabled: true, children: vec![MenuNode::default()], ..Default::default() },
            ],
            ..Default::default()
        };
        let v = tray(&n);
        assert_eq!(v.len(), 3);
        assert_eq!(v[0].action, Action::Tray(1));
        assert!(v[1].separator);
        assert_eq!((v[2].text.as_str(), v[2].keep_open, v[2].action.clone()), ("Recent  ›", true, Action::TraySub(4)));
    }

    #[test]
    fn material_groups_and_keys() {
        let v = system("DP-1", 0, "m", "linux");
        let g = groups(&v);
        // About alone; Settings alone; Repair alone; Sleep..Shut Down; Lock..Log Out
        assert_eq!(g[0], (true, true));
        assert_eq!((g[6], g[7], g[8]), ((true, false), (false, false), (false, true)));
        assert_eq!(step(&v, -1, 1), 0);
        assert_eq!(step(&v, 0, 1), 2, "separators are skipped");
        assert_eq!(step(&v, 0, -1), (v.len() - 1) as i32);
        assert_eq!(step(&v, -1, -1), (v.len() - 1) as i32, "Up from nothing: the last row");
        assert!(width(&v) >= 220.0);
        assert_eq!(space(5, "DP-1", &[("DP-1".into(), "Built-in".into())])[0].enabled, false);
        assert_eq!(space(5, "DP-1", &[("DP-1".into(), "Built-in".into()), ("HDMI-A-1".into(), "TV".into())])[0].text, "Move to TV (HDMI-A-1)");
    }
}

#[cfg(test)]
mod tray_back {
    use super::*;

    #[test]
    fn a_submenu_starts_with_a_way_back() {
        let node = MenuNode::default();
        let v = tray_in(&node, Some(""));
        assert_eq!((v[0].text.as_str(), v[0].action.clone(), v[0].keep_open), ("‹  Back", Action::TrayBack, true));
        assert!(tray_in(&node, None).is_empty());
    }

    #[test]
    fn a_menu_waits_then_says_when_there_is_none() {
        assert_eq!((tray_waiting(false)[0].text.as_str(), tray_waiting(false)[0].enabled), ("Loading…", false));
        let none = tray_answer(&MenuNode::default(), None, true);
        assert_eq!(none.len(), 1);
        assert_eq!(none[0].text, "No menu");
        // in a submenu: the way back stays
        let sub = tray_answer(&MenuNode::default(), Some(""), false);
        assert_eq!((sub[0].action.clone(), sub[2].text.as_str()), (Action::TrayBack, "No menu"));
        let one = MenuNode { children: vec![MenuNode { id: 4, label: "Quit".into(), enabled: true, visible: true, ..Default::default() }], ..Default::default() };
        let rows = tray_answer(&one, None, false);
        assert_eq!((rows.len(), rows[0].action.clone()), (1, Action::Tray(4)));
    }
}
