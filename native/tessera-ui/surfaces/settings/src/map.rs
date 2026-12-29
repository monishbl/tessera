//! Settings' map (shell/common/SettingsMap.js): the sidebar's pages under
//! their groups, the pages shown as a part of another, where older page ids
//! go, and the former names search still finds. Tests keep it equal to the
//! JS file.

pub struct Section {
    pub id: &'static str,
    pub name: &'static str,
    pub icon: &'static str,
    pub color: &'static str,
    pub group: &'static str,
}

macro_rules! s {
    ($id:literal, $name:literal, $icon:literal, $color:literal, $group:literal) => {
        Section { id: $id, name: $name, icon: $icon, color: $color, group: $group }
    };
}

pub const SECTIONS: &[Section] = &[
    s!("appearance", "Appearance", "circle-half", "#5E5CE6", "Look & Feel"),
    s!("wallpaper", "Wallpaper", "image", "#32ADE6", "Look & Feel"),
    s!("desktop", "Desktop & Widgets", "squares-four", "#FF9F0A", "Look & Feel"),
    s!("menubar", "Menu Bar & Dock", "list", "#8E8E93", "Look & Feel"),
    s!("lock", "Lock & Login Screen", "lock", "#636366", "Look & Feel"),
    s!("notifications", "Notifications & Island", "bell", "#FF453A", "Notifications"),
    s!("focus", "Focus", "moon", "#5E5CE6", "Notifications"),
    s!("windowrules", "Windows & Spaces", "app-window", "#FF375F", "Windows"),
    s!("displays", "Displays", "monitor", "#0A84FF", "Devices"),
    s!("sound", "Sound", "speaker-high", "#FF375F", "Devices"),
    s!("network", "Wi-Fi & Bluetooth", "wifi-high", "#0A84FF", "Devices"),
    s!("mouse", "Mouse & Trackpad", "mouse", "#636366", "Devices"),
    s!("phone", "Phone & Sharing", "device-mobile", "#30D158", "Devices"),
    s!("printers", "Printers", "printer", "#8E8E93", "Devices"),
    // (28 Nov: Automations beside the shortcuts, both ways to make things happen)
    s!("shortcuts", "Keyboard", "keyboard", "#636366", "Keyboard & Automations"),
    s!("automations", "Automations", "lightning", "#FF9F0A", "Keyboard & Automations"),
    s!("accounts", "Accounts", "user-circle", "#4285F4", "Accounts & Apps"),
    s!("calendar", "Calendar", "calendar-blank", "#FF453A", "Accounts & Apps"),
    s!("ai", "AI & Sidebar", "sparkle", "#BF5AF2", "Accounts & Apps"),
    s!("defaultapps", "Default Apps", "browsers", "#0A84FF", "Accounts & Apps"),
    s!("security", "Privacy & Security", "shield-check", "#0A84FF", "System"),
    s!("power", "Battery & Power", "battery-high", "#30D158", "System"),
    s!("accessibility", "Accessibility", "person-arms-spread", "#0A84FF", "System"),
    s!("health", "Health", "heartbeat", "#FF375F", "System"),
    s!("screentime", "Screen time", "hourglass-medium", "#5E5CE6", "System"),
    s!("update", "Software Update", "arrow-circle-up", "#8E8E93", "System"),
    s!("about", "About", "info", "#30D158", "System"),
];

/// Sections only the Rust Settings has (the QML's SettingsMap.js is frozen)
pub const RUST_ONLY: &[&str] = &["health", "automations", "screentime", "printers"];

/// Sections the Rust Settings shows under another group than the frozen
/// SettingsMap.js: (id, the JS's group)
pub const RUST_GROUPS: &[(&str, &str)] = &[("shortcuts", "Devices")];

/// The frozen SettingsMap.js's group for a section
pub fn qml_group(s: &Section) -> &'static str {
    RUST_GROUPS.iter().find(|g| g.0 == s.id).map_or(s.group, |g| g.1)
}

/// Page files shown as a part of another page: (file, page, part heading)
pub const PARTS: &[(&str, &str, &str)] = &[
    ("dock", "menubar", "Dock"),
    ("controlcenter", "menubar", "Quick Settings"),
    ("appearance-windows", "windowrules", "Windows, Stages and Overview"),
    ("bluetooth", "network", "Bluetooth"),
    ("trackpad", "mouse", "Trackpad"),
    ("dictation", "shortcuts", "Dictation"),
    ("sharing", "phone", "Sharing"),
    ("google", "accounts", "Google"),
    ("icloud", "accounts", "iCloud"),
    ("microsoft", "accounts", "Microsoft 365"),
    ("sidebar", "ai", "Sidebar"),
    ("biometrics", "security", ""),
];

/// Parts that open on their own (`settings biometrics`): (file, its own
/// title). PARTS keeps the frozen SettingsMap.js's empty heading; the header
/// shows this title under its section's crumb instead of an empty one.
pub const PART_TITLES: &[(&str, &str)] = &[("biometrics", "Face & Fingerprint")];

/// Older page ids -> (page, part to show)
pub const ALIASES: &[(&str, &str, &str)] = &[
    ("dock", "menubar", "Dock"),
    ("controlcenter", "menubar", "Quick Settings"),
    ("menubar/island", "notifications/island", ""),
    ("appearance/windows", "windowrules", "Windows, Stages and Overview"),
    ("appearance/cooldown", "power/cooldown", ""),
    ("bluetooth", "network", "Bluetooth"),
    ("trackpad", "mouse", "Trackpad"),
    ("trackpad/gestures", "mouse/gestures", ""),
    ("dictation", "shortcuts", "Dictation"),
    ("sharing", "phone", "Sharing"),
    ("google", "accounts", "Google"),
    ("icloud", "accounts", "iCloud"),
    ("microsoft", "accounts", "Microsoft 365"),
    ("sidebar", "ai", "Sidebar"),
    ("loginitems", "about/loginitems", ""),
    ("bugreport", "about/bugreport", ""),
];

/// Former names (lower case) -> today's
pub const FORMER: &[(&str, &str)] = &[
    ("spotlight", "search"),
    ("mission control", "all windows"),
    ("app exposé", "app windows"),
    ("exposé", "app windows"),
    ("app library", "app drawer"),
    ("launchpad", "app drawer"),
    ("stage manager", "stages"),
    ("standby", "bedside mode"),
    ("smart stack", "widget stack"),
    ("quick look", "quick preview"),
    ("app store", "software"),
    ("control center", "quick settings"),
    ("control centre", "quick settings"),
    ("liquid glass", "glass"),
    ("dynamic island", "island"),
];

pub fn section(id: &str) -> Option<&'static Section> {
    SECTIONS.iter().find(|s| s.id == id)
}

/// The section a page id is in ("about/health" -> about)
pub fn section_of(page: &str) -> Option<&'static Section> {
    section(section_id_of(page))
}

/// A part opened on its own: (the section it's a part of, its title)
pub fn standalone_part(page: &str) -> Option<(&'static Section, &'static str)> {
    let title = PART_TITLES.iter().find(|t| t.0 == page)?.1;
    let parent = PARTS.iter().find(|p| p.0 == page)?.1;
    Some((section(parent)?, title))
}

/// The section id a page belongs to: its first segment, or the section a
/// part opened on its own is a part of ("biometrics" -> security)
pub fn section_id_of(page: &str) -> &str {
    match standalone_part(page) {
        Some((s, _)) => s.id,
        None => page.split('/').next().unwrap_or(""),
    }
}

/// Where an older id goes now: (page, part) or None (the Rust Settings'
/// own moves first: they override the frozen SettingsMap.js's)
pub fn alias(page: &str) -> Option<(&'static str, &'static str)> {
    RUST_ALIASES.iter().chain(ALIASES).find(|a| a.0 == page).map(|a| (a.1, a.2))
}

/// Older page ids only the Rust Settings moved (SettingsMap.js is frozen):
/// (id, page, part). About → System health is part of the one Health page
/// now (22 Nov): links, search hits and `open settings about/health` land
/// there. 28 Nov: everything AI is under AI & Sidebar (Assistant, the
/// sidebar's options, each a page of their own there)
pub const RUST_ALIASES: &[(&str, &str, &str)] = &[
    ("about/health", "health", ""),
    ("assistant", "ai/assistant", ""),
    ("sidebar", "ai/sidebar", ""),
];

/// Rows and groups that moved to another page (28 Nov, AI & Sidebar's
/// pages): (the page they were on, their label, the page they're on now).
/// A link or a search hit to the old place (`settings ai "Live Translate"`)
/// opens the new one and shows the row there
pub const MOVED: &[(&str, &str, &str)] = &[
    // AI & Sidebar's one page became its overview and pages
    ("ai", "Your models", "ai/models"),
    ("ai", "Selected model", "ai/models"),
    ("ai", "Add model", "ai/models"),
    ("ai", "Edit model", "ai/models"),
    ("ai", "Cloud models", "ai/models"),
    ("ai", "Display name", "ai/models"),
    ("ai", "Provider", "ai/models"),
    ("ai", "Model ID", "ai/models"),
    ("ai", "Authentication", "ai/models"),
    ("ai", "API base URL", "ai/models"),
    ("ai", "Google Cloud project", "ai/models"),
    ("ai", "Location", "ai/models"),
    ("ai", "API key", "ai/models"),
    ("ai", "OAuth access token", "ai/models"),
    ("ai", "Max output tokens", "ai/models"),
    ("ai", "Reads pictures", "ai/models"),
    ("ai", "Adaptive thinking", "ai/models"),
    ("ai", "Conversation", "ai/sidebar"),
    ("ai", "Style", "ai/sidebar"),
    ("ai", "Your note", "ai/sidebar"),
    ("ai", "Effort", "ai/sidebar"),
    ("ai", "Show reasoning summary", "ai/sidebar"),
    ("ai", "Chat history", "ai/sidebar"),
    ("ai", "Keep chat history", "ai/sidebar"),
    ("ai", "Delete chats older than", "ai/sidebar"),
    ("ai", "Saved chats", "ai/sidebar"),
    ("ai", "Sidebar", "ai/sidebar"),
    ("ai", "GIFs", "ai/sidebar"),
    ("ai", "KLIPY app key", "ai/sidebar"),
    ("ai", "Content filter", "ai/sidebar"),
    ("ai", "Anime", "ai/sidebar"),
    ("ai", "Show Anime tab", "ai/sidebar"),
    ("ai", "Allow explicit results", "ai/sidebar"),
    ("ai", "Overlay", "ai/sidebar"),
    ("ai", "Gaming overlays", "ai/sidebar"),
    ("ai", "Live Translate", "ai/writing"),
    ("ai", "Translate to", "ai/writing"),
    ("ai", "Ask before sending from Circle to Search", "ai/writing"),
    ("ai", "Ask before sending live captions", "ai/writing"),
    // Circle to Search's AI parts: their own page (the edge light stays in Appearance)
    ("appearance", "Search the web", "ai/circle"),
    // the digest's private apps: one list for every AI feature
    ("notifications/digest", "Private apps", "ai/privacy"),
];

/// The page a row on `page` called `target` is on now (MOVED), else `page`
pub fn moved<'a>(page: &'a str, target: &str) -> &'a str {
    MOVED.iter().find(|m| m.0 == page && m.1 == target).map_or(page, |m| m.2)
}

/// A search with any former name swapped for today's (longest first)
pub fn search_query(q: &str) -> String {
    let mut keys: Vec<&(&str, &str)> = FORMER.iter().collect();
    keys.sort_by_key(|k| std::cmp::Reverse(k.0.chars().count()));
    let mut q = q.to_string();
    for (old, new) in keys {
        q = q.split(old).collect::<Vec<_>>().join(new);
    }
    q
}

/// The page a search hit in page file `file` (no .qml) belongs to, and the
/// part heading it's under ("" when none)
pub fn page_of_file(file: &str) -> (String, String) {
    if let Some(p) = PARTS.iter().find(|p| p.0 == file) {
        return (p.1.to_string(), p.2.to_string());
    }
    let page = file.replacen('-', "/", 1);
    // (a QML page the Rust Settings shows elsewhere: its hits go there)
    match RUST_ALIASES.iter().find(|a| a.0 == page) {
        Some(a) => (a.1.to_string(), a.2.to_string()),
        None => (page, String::new()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn js() -> String {
        std::fs::read_to_string(std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../../../shell/common/SettingsMap.js")).unwrap()
    }

    #[test]
    fn the_same_as_settings_map_js() {
        let js = js();
        for s in SECTIONS.iter().filter(|s| !RUST_ONLY.contains(&s.id)) {
            let line = format!("{{ id: \"{}\", name: \"{}\", icon: \"{}\", color: \"{}\", group: \"{}\" }}", s.id, s.name, s.icon, s.color, qml_group(s));
            assert!(js.contains(&line), "{line}");
        }
        assert_eq!(js.matches("{ id: \"").count(), SECTIONS.len() - RUST_ONLY.len());
        for p in PARTS {
            assert!(js.contains(&format!("\"{}\": {{ page: \"{}\", part: \"{}\" }}", p.0, p.1, p.2)), "{}", p.0);
        }
        for a in ALIASES {
            let line = if a.2.is_empty() { format!("\"{}\": {{ page: \"{}\" }}", a.0, a.1) } else { format!("\"{}\": {{ page: \"{}\", part: \"{}\" }}", a.0, a.1, a.2) };
            assert!(js.contains(&line), "{line}");
        }
        for f in FORMER {
            assert!(js.contains(&format!("\"{}\": \"{}\"", f.0, f.1)), "{}", f.0);
        }
    }

    #[test]
    fn former_names_find_todays() {
        assert_eq!(search_query("spotlight"), "search");
        assert_eq!(search_query("app exposé windows"), "app windows windows");
        assert_eq!(search_query("dock"), "dock");
    }

    #[test]
    fn pages_of_files() {
        assert_eq!(page_of_file("dock"), ("menubar".into(), "Dock".into()));
        // (System health is a part of the one Health page in the Rust Settings)
        assert_eq!(page_of_file("about-health"), ("health".into(), "".into()));
        assert_eq!(alias("about/health"), Some(("health", "")));
        assert_eq!(page_of_file("about-bugreport"), ("about/bugreport".into(), "".into()));
        assert_eq!(page_of_file("appearance"), ("appearance".into(), "".into()));
        assert_eq!(section_of("about/health").unwrap().name, "About");
        assert_eq!(alias("trackpad"), Some(("mouse", "Trackpad")));
    }

    #[test]
    fn parts_opened_alone_have_a_title_and_a_section() {
        // (every part with an empty heading that opens on its own names itself)
        for p in PARTS.iter().filter(|p| p.2.is_empty()) {
            let (sec, title) = standalone_part(p.0).unwrap_or_else(|| panic!("{} has no title", p.0));
            assert!(!title.is_empty());
            assert_eq!(sec.id, p.1);
        }
        assert_eq!(standalone_part("biometrics").map(|(s, t)| (s.name, t)), Some(("Privacy & Security", "Face & Fingerprint")));
        assert_eq!(section_id_of("biometrics"), "security");
        assert_eq!(section_of("biometrics").unwrap().id, "security");
        assert_eq!(section_id_of("about/health"), "about");
        assert!(standalone_part("security").is_none());
    }
}
