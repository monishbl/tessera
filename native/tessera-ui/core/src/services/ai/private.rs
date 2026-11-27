//! Apps whose text never goes to a cloud model or the web (Settings → AI &
//! Sidebar → Privacy): `ai.privateApps` (window classes or app names, any
//! case) and the password managers, always. Every AI feature asks here:
//! text actions, Live Translate (Circle to Search, captions), the digest,
//! the assistant and voice. A model on this computer can still be used.

use serde_json::Value;

/// Password managers and keyrings: always private, whatever the setting says
/// (window classes, desktop ids and names, lower case)
pub const ALWAYS_PRIVATE: &[&str] = &[
    "org.keepassxc.keepassxc",
    "keepassxc",
    "bitwarden",
    "com.bitwarden.desktop",
    "1password",
    "org.gnome.seahorse.application",
    "seahorse",
    "proton pass",
    "proton-pass",
    "me.proton.pass",
    "org.gnome.world.secrets",
    "secrets",
    "kwalletmanager5",
    "org.kde.kwalletmanager",
];

/// The password managers as Settings names them
pub const ALWAYS_PRIVATE_NAMES: &str = "KeePassXC, Bitwarden, 1Password, Proton Pass, Secrets, Passwords and Keys and KWallet";

/// `ai.privateApps`, trimmed and in lower case
pub fn listed(cfg: &Value) -> Vec<String> {
    cfg["ai"]["privateApps"].as_array().into_iter().flatten().filter_map(Value::as_str).map(|s| s.trim().to_lowercase()).filter(|s| !s.is_empty()).collect()
}

/// Every name that counts as private: the list, then the password managers
pub fn all(cfg: &Value) -> Vec<String> {
    let mut v = listed(cfg);
    v.extend(ALWAYS_PRIVATE.iter().map(|s| s.to_string()));
    v
}

/// The app (a window class, a desktop id or an app's name) is private
pub fn is_private(cfg: &Value, app: &str) -> bool {
    let a = app.trim().to_lowercase();
    !a.is_empty() && (ALWAYS_PRIVATE.contains(&a.as_str()) || listed(cfg).iter().any(|x| *x == a))
}

/// What to add to `ai.privateApps` for an app picked from the installed
/// ones: its window class (StartupWMClass, else its desktop id) and its
/// name, once each, so the window (text actions, translate, the assistant)
/// and its notifications (the digest) both count
pub fn entries_for(class: &str, name: &str) -> Vec<String> {
    let mut v: Vec<String> = Vec::new();
    for s in [class.trim(), name.trim()] {
        if !s.is_empty() && !v.iter().any(|x| x.eq_ignore_ascii_case(s)) {
            v.push(s.to_string());
        }
    }
    v
}

/// The list with these entries added (case kept; an entry there in any case isn't added again)
pub fn added(list: &[String], new: &[String]) -> Vec<String> {
    let mut out = list.to_vec();
    for n in new {
        if !out.iter().any(|x| x.trim().eq_ignore_ascii_case(n.trim())) {
            out.push(n.clone());
        }
    }
    out
}

/// The list without these entries (any case)
pub fn removed(list: &[String], gone: &[String]) -> Vec<String> {
    list.iter().filter(|x| !gone.iter().any(|g| g.trim().eq_ignore_ascii_case(x.trim()))).cloned().collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn listed_apps_and_password_managers() {
        let cfg = json!({"ai": {"privateApps": ["Signal", " org.mozilla.firefox ", ""]}});
        assert!(is_private(&cfg, "signal") && is_private(&cfg, "org.mozilla.firefox"));
        assert!(is_private(&json!({}), "org.keepassxc.KeePassXC"));
        assert!(is_private(&json!({}), "Bitwarden"));
        assert!(!is_private(&cfg, "kitty") && !is_private(&cfg, "") && !is_private(&json!({}), "signal"));
        assert_eq!(listed(&cfg), vec!["signal", "org.mozilla.firefox"]);
        assert!(all(&cfg).contains(&"keepassxc".to_string()));
    }

    #[test]
    fn picking_an_app_adds_its_class_and_name() {
        assert_eq!(entries_for("org.keepassxc.KeePassXC", "KeePassXC"), vec!["org.keepassxc.KeePassXC", "KeePassXC"]);
        assert_eq!(entries_for("signal", "Signal"), vec!["signal"]);
        assert_eq!(entries_for("", "Bank"), vec!["Bank"]);
        let l = added(&["Signal".to_string()], &entries_for("signal", "Signal"));
        assert_eq!(l, vec!["Signal"]);
        let l = added(&l, &["firefox".to_string()]);
        assert_eq!(l, vec!["Signal", "firefox"]);
        assert_eq!(removed(&l, &["SIGNAL".to_string()]), vec!["firefox"]);
    }
}
