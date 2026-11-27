//! The one executor for voice_intent's allow-listed actions: each Action
//! becomes the host call the shell already has for it (the same ones
//! Spotlight's intents, the keys and Control Center use). Nothing here runs
//! a command line made from words: an app is started from its desktop entry,
//! a web search opens the search engine's page for the words.
//!
//! Callers (the voice service, and the island assistant later) decide when:
//! `voice_intent::needs_confirm` first (one click or a "yes"), then `run`.
//!
//!   resolve(h, &action)  the app named in it, as its desktop entry's name and
//!                        id (Err: no such app; the words may go to the AI)
//!   run(h, &action)      do it (Err: why it couldn't)

use super::voice_intent::{find_app, Action};
use serde_json::json;
use tessera_core::host::Host;
use tessera_core::services::apps::Apps;

/// Names that mean Tessera's own Settings, not an app
fn is_settings(app: &str) -> bool {
    matches!(app.trim().to_lowercase().as_str(), "settings" | "system settings" | "tessera settings" | "preferences" | "system preferences")
}

/// An app's name as said → (its shown name, its entry id); Settings is ("Settings", "")
pub fn app_entry(h: &Host, said: &str) -> Option<(String, String)> {
    if is_settings(said) {
        return Some(("Settings".into(), String::new()));
    }
    let apps = h.st.shell.get::<Apps>()?;
    find_app(&apps.entries, said).map(|e| (e.name.clone(), e.id.clone()))
}

/// The action with its app's real name in it ("firefox" → "Firefox"), or
/// Err(the name as said) when there's no such app
pub fn resolve(h: &Host, a: &Action) -> Result<Action, String> {
    let named = |app: &str, f: fn(String) -> Action| -> Result<Action, String> { app_entry(h, app).map(|(name, _)| f(name)).ok_or_else(|| app.to_string()) };
    match a {
        Action::OpenApp { app } => named(app, |app| Action::OpenApp { app }),
        Action::SwitchApp { app } => named(app, |app| Action::SwitchApp { app }),
        Action::QuitApp { app } => named(app, |app| Action::QuitApp { app }),
        Action::CloseApp { app } if !app.is_empty() => named(app, |app| Action::CloseApp { app }),
        other => Ok(other.clone()),
    }
}

/// Do it now
pub fn run(h: &mut Host, a: &Action) -> Result<(), String> {
    let shortcut = |h: &mut Host, name: &str| h.ask("shortcut", json!([name]));
    let entry = |h: &Host, app: &str| app_entry(h, app).ok_or_else(|| format!("Couldn't find {app}"));
    match a {
        Action::OpenApp { app } | Action::SwitchApp { app } => {
            let (_, id) = entry(h, app)?;
            if id.is_empty() {
                h.ask("panels.openSettings", json!([]));
            } else {
                h.ask("apps.activateOrLaunch", json!([id]));
            }
        }
        Action::CloseApp { app } if app.is_empty() => tessera_core::services::hypr::dispatch("hl.dsp.window.close()"),
        Action::CloseApp { app } | Action::QuitApp { app } => {
            let (_, id) = entry(h, app)?;
            if id.is_empty() {
                h.ask("panels.closeOpen", json!([]));
            } else {
                h.ask("apps.quit", json!([id]));
            }
        }
        Action::GoSpace { n } => h.ask("spaces.key", json!(["focus", n.to_string()])),
        Action::MoveWindow { n } => h.ask("spaces.key", json!(["move", n.to_string()])),
        Action::Timer { secs, label } => h.ask("alarms.addTimer", json!([secs, label])),
        Action::Dnd { on: true, minutes } => h.ask("focus.activate", json!(["dnd", *minutes as i64 * 60_000, false])),
        Action::Dnd { on: false, .. } => h.ask("focus.deactivate", json!([])),
        Action::Wifi { on } => h.ask("network.setWifi", json!([on])),
        Action::Bluetooth { on } => h.ask("devices.setBluetooth", json!([on])),
        Action::Volume { level } => h.ask("audio.setVolume", json!([*level as f64 / 100.0])),
        Action::VolumeStep { up } => shortcut(h, if *up { "volumeUp" } else { "volumeDown" }),
        Action::Mute { on } => h.ask("audio.setMuted", json!([on])),
        Action::Brightness { level } => h.ask("brightness.set", json!([*level as f64 / 100.0])),
        Action::BrightnessStep { up } => shortcut(h, if *up { "brightnessUp" } else { "brightnessDown" }),
        Action::WebSearch { query } => {
            let cfg = h.cfg().clone();
            let q = query.clone();
            std::thread::spawn(move || {
                let url = tessera_core::weblink::search::url(&cfg, &q);
                tessera_core::weblink::open_with(&cfg, &url);
            });
        }
        Action::Lock => shortcut(h, "lock"),
        Action::Screenshot { area } => shortcut(h, if *area { "screenshotRegion" } else { "screenshotScreen" }),
        Action::Appearance { dark } => h.ask("system.setAppearance", json!([if *dark { "dark" } else { "light" }])),
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_by_its_names() {
        for s in ["Settings", "system settings", " preferences "] {
            assert!(is_settings(s), "{s}");
        }
        assert!(!is_settings("firefox"));
    }
}
