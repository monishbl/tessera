//! The assistant's own tools, run (tools.rs says what they are and what
//! asks first): a link in a named browser, tiling and full screen, media,
//! typing and keys into the app in front, read-only commands. Voice's
//! actions go to their one executor (screen/voice_exec.rs) as before;
//! `resolve` finds the app or browser named first, fuzzily (intent.rs).
//!
//! Typing and keys go only to the app that was in front when the
//! assistant opened (`front`), once it has the keyboard again (the centre
//! lets go as it moves into the island), never to an app marked private
//! (`ai.privateApps`), never while the screen is locked. Text is pasted
//! (wl-copy, then Hyprland's Ctrl+V, as dictation does: wtype's keymap gave
//! Electron apps boxes), and the clipboard's text before it is put back.

use super::intent;
use super::shell;
use super::tools::Tool;
use crate::screen::voice_exec::{self as exec, Got, Out};
use crate::screen::voice_intent::Action;
use std::time::{Duration, Instant};
use tessera_core::host::Host;
use tessera_core::services::apps::{self, Apps, Entry};

/// One key press: Hyprland's mods ("CTRL SHIFT") and key ("T", "Return");
/// `paste`: the app's own paste (Ctrl+V, terminals Ctrl+Shift+V)
#[derive(Clone, Debug, PartialEq)]
pub struct Combo {
    pub mods: String,
    pub key: String,
    pub paste: bool,
}

fn key_name(w: &str) -> Option<String> {
    let w = w.to_lowercase();
    Some(match w.as_str() {
        "enter" | "return" => "Return".into(),
        "esc" | "escape" => "Escape".into(),
        "tab" => "Tab".into(),
        "space" | "spacebar" => "space".into(),
        "backspace" => "BackSpace".into(),
        "delete" | "del" => "Delete".into(),
        "home" => "Home".into(),
        "end" => "End".into(),
        "pageup" | "pgup" => "Prior".into(),
        "pagedown" | "pgdn" => "Next".into(),
        "up" => "Up".into(),
        "down" => "Down".into(),
        "left" => "Left".into(),
        "right" => "Right".into(),
        "insert" => "Insert".into(),
        "plus" | "equal" | "equals" => "equal".into(),
        "minus" => "minus".into(),
        "comma" => "comma".into(),
        "period" | "dot" => "period".into(),
        "slash" => "slash".into(),
        "semicolon" => "semicolon".into(),
        "f1" | "f2" | "f3" | "f4" | "f5" | "f6" | "f7" | "f8" | "f9" | "f10" | "f11" | "f12" => w.to_uppercase(),
        _ if w.chars().count() == 1 && w.chars().all(|c| c.is_ascii_alphanumeric()) => w.to_uppercase(),
        _ => return None,
    })
}

/// "ctrl+t", "control T", "ctrl shift t", "down down enter", "ctrl+c, ctrl+v",
/// "paste", "select all" → the presses (Err: why not, said to the model).
/// Never Super (the desktop's own shortcuts) nor Ctrl+Alt+Delete and its kind
pub fn combos(keys: &str) -> Result<Vec<Combo>, String> {
    let low = keys.to_lowercase().replace("select all", "ctrl+a").replace("page up", "pageup").replace("page down", "pagedown").replace(" then ", " ").replace(" and ", " ");
    let mut out: Vec<Combo> = Vec::new();
    let mut mods: Vec<&str> = Vec::new();
    for t in low.split(|c: char| c == '+' || c == ',' || c.is_whitespace() || c == '-').filter(|t| !t.is_empty()) {
        let m = match t {
            "ctrl" | "control" | "ctl" => Some("CTRL"),
            "shift" => Some("SHIFT"),
            "alt" | "option" => Some("ALT"),
            "super" | "win" | "windows" | "meta" | "cmd" | "command" | "logo" => return Err("Super shortcuts aren't pressed for you: they're the desktop's own.".into()),
            _ => None,
        };
        if let Some(m) = m {
            if !mods.contains(&m) {
                mods.push(m);
            }
            continue;
        }
        let named = match t {
            "paste" => Some(Combo { mods: String::new(), key: String::new(), paste: true }),
            "copy" => Some(Combo { mods: "CTRL".into(), key: "C".into(), paste: false }),
            "cut" => Some(Combo { mods: "CTRL".into(), key: "X".into(), paste: false }),
            "undo" => Some(Combo { mods: "CTRL".into(), key: "Z".into(), paste: false }),
            "redo" => Some(Combo { mods: "CTRL SHIFT".into(), key: "Z".into(), paste: false }),
            _ => None,
        };
        let c = match named {
            Some(c) if mods.is_empty() => c,
            _ => {
                let key = key_name(t).ok_or_else(|| format!("I don't know the key “{t}”."))?;
                Combo { mods: mods.join(" "), key, paste: false }
            }
        };
        let ca = c.mods.contains("CTRL") && c.mods.contains("ALT");
        if ca && (["Delete", "BackSpace"].contains(&c.key.as_str()) || c.key.starts_with('F')) {
            return Err("That shortcut isn't pressed for you.".into());
        }
        out.push(c);
        mods.clear();
        if out.len() > 12 {
            return Err("At most 12 key presses at a time.".into());
        }
    }
    if !mods.is_empty() {
        return Err("Say which key goes with the modifier (like ctrl+t).".into());
    }
    if out.is_empty() {
        return Err("No keys were given.".into());
    }
    Ok(out)
}

fn entries(h: &Host) -> Vec<Entry> {
    h.st.shell.get::<Apps>().map(|a| a.entries.clone()).unwrap_or_default()
}

/// The app or browser named in it, as its entry's name (found fuzzily:
/// "fire fox" → Firefox, "zen browser" → Zen Browser). Err: no such app or
/// browser here (said as it is to the user)
pub fn resolve(h: &Host, t: &Tool) -> Result<Tool, String> {
    let list = entries(h);
    let named = |app: &str| -> Result<String, String> {
        if exec::app_entry(h, app).is_some() {
            // (Settings, or a name voice's rules know as it is)
            return Ok(exec::app_entry(h, app).map(|(n, _)| n).unwrap_or_else(|| app.to_string()));
        }
        intent::find_app(&list, app).map(|e| e.name.clone()).ok_or_else(|| format!("There's no app called {app} on this computer."))
    };
    Ok(match t {
        Tool::Act(Action::OpenApp { app }) | Tool::Act(Action::SwitchApp { app }) => Tool::Act(Action::OpenApp { app: named(app)? }),
        Tool::Act(Action::CloseApp { app }) if !app.is_empty() => Tool::Act(Action::CloseApp { app: named(app)? }),
        Tool::Act(Action::QuitApp { app }) => Tool::Act(Action::QuitApp { app: named(app)? }),
        Tool::WebOpen { url, browser } if !browser.is_empty() => match intent::find_browser(&list, browser) {
            Some(e) => Tool::WebOpen { url: url.clone(), browser: e.name.clone() },
            None => return Err(format!("There's no browser called {} here.", browser.trim())),
        },
        other => other.clone(),
    })
}

/// How long the centre takes to move into the island (and let go of the keyboard)
pub const SETTLE: Duration = Duration::from_millis(350);

/// The window classes Tessera's own (the island, the centre…) and the app in front
fn active_class() -> String {
    tessera_core::util::active_class()
}

/// Wait (on a thread, at most `most`) until `front` has the keyboard again
/// (the centre moving into the island lets it go): the class in front then
fn wait_for(front: &str, most: Duration) -> String {
    let until = Instant::now() + most;
    loop {
        let c = active_class();
        let ours = c.is_empty() || tessera_core::wm::own_window(&c);
        if (!ours && (front.is_empty() || c == front)) || Instant::now() >= until {
            return c;
        }
        std::thread::sleep(Duration::from_millis(60));
    }
}

fn send_keys(c: &Combo, class: &str) -> bool {
    if c.paste {
        return tessera_core::util::paste_shortcut(class);
    }
    let r = tessera_core::services::hypr::request(&format!("dispatch hl.dsp.send_shortcut({{ mods = \"{}\", key = \"{}\" }})", c.mods, c.key));
    matches!(r, Ok(s) if s.trim() == "ok")
}

/// Why typing into what's in front isn't allowed (None: it is)
pub fn may_type(cfg: &serde_json::Value, locked: bool, class: &str) -> Option<String> {
    if locked {
        return Some("The screen is locked: nothing is typed.".into());
    }
    if class.is_empty() || tessera_core::wm::own_window(class) {
        return Some("No app has the keyboard, so nothing was typed.".into());
    }
    if tessera_core::services::ai::private::is_private(cfg, class) {
        let name = tessera_core::util::desktop_name(class).unwrap_or_else(|| class.to_string());
        return Some(format!("{name} is marked private, so I don't type into it."));
    }
    None
}

/// Run one of the assistant's own tools (voice's actions: voice_exec's
/// `answer`). `front`: the app in front when the assistant opened (lower case)
pub fn run(h: &mut Host, t: &Tool, front: &str, done: impl FnOnce(Got) + Send + 'static) -> Out {
    match t {
        Tool::Act(a) => exec::answer(h, a, done),
        Tool::WebOpen { url, browser } => {
            if browser.is_empty() {
                tessera_core::weblink::open(url);
                return Out::Now(Got::ok(format!("Opened {url} in the default browser.")));
            }
            let list = entries(h);
            let Some(e) = list.iter().find(|e| e.name == *browser).or_else(|| intent::find_browser(&list, browser)) else {
                return Out::Now(Got::fail(format!("There's no browser called {browser} here.")));
            };
            let mut argv = apps::command_for(e);
            argv.push(url.clone());
            apps::run(argv, &e.id, (!e.dir.is_empty()).then(|| e.dir.clone()));
            Out::Now(Got::ok(format!("Opened {url} in {}.", e.name)))
        }
        Tool::Tile { to } => {
            if to == "fullscreen" {
                tessera_core::services::hypr::dispatch("hl.dsp.window.fullscreen({ mode = \"fullscreen\", action = \"toggle\" })");
            } else {
                h.ask("tiling.snap", serde_json::json!([to]));
            }
            Out::Now(Got::ok(super::tools::done_words(t)))
        }
        Tool::Media { cmd } => {
            let st = h.state("media");
            if st.is_null() {
                return Out::Now(Got::fail("Nothing is playing: no music or video player is open."));
            }
            let playing = st["playing"].as_bool().unwrap_or(false);
            let what = st["title"].as_str().unwrap_or("").to_string();
            let call = match cmd.as_str() {
                "pause" if !playing => return Out::Now(Got::ok("Nothing is playing right now.")),
                "play" if playing => return Out::Now(Got::ok(format!("{} is already playing.", if what.is_empty() { "It" } else { what.as_str() }))),
                "next" => "next",
                "previous" => "previous",
                _ => "playPause",
            };
            h.ask("media.control", serde_json::json!([call]));
            Out::Now(Got::ok(super::tools::done_words(t)))
        }
        Tool::Type { text, enter } => {
            let (cfg, locked, front, text, enter) = (h.cfg().clone(), h.state("locked").as_bool().unwrap_or(false), front.to_string(), text.clone(), *enter);
            std::thread::spawn(move || {
                // (the centre moves into the island first and lets the keyboard go)
                std::thread::sleep(SETTLE);
                let class = wait_for(&front, Duration::from_millis(1500));
                if let Some(why) = may_type(&cfg, locked, &class) {
                    return done(Got::fail(why));
                }
                // (what was on the clipboard goes back after)
                let before = match tessera_core::paste::read_text(Instant::now() + Duration::from_millis(800)) {
                    Some(tessera_core::paste::Got::Text(t)) => Some(t),
                    _ => None,
                };
                if !tessera_core::util::pipe_to_wait(&["wl-copy"], text.as_bytes()) {
                    return done(Got::fail("Couldn't type it: wl-copy didn't take the text."));
                }
                std::thread::sleep(Duration::from_millis(120));
                let ok = tessera_core::util::paste_shortcut(&class);
                if ok && enter {
                    std::thread::sleep(Duration::from_millis(80));
                    send_keys(&Combo { mods: String::new(), key: "Return".into(), paste: false }, &class);
                }
                if let Some(b) = before {
                    std::thread::sleep(Duration::from_millis(400));
                    tessera_core::util::pipe_to_wait(&["wl-copy"], b.as_bytes());
                }
                done(if ok { Got::ok(format!("Typed {} characters into {class}.", text.chars().count())) } else { Got::fail("Couldn't type it: Hyprland didn't take the paste.") })
            });
            Out::Later
        }
        Tool::Keys { keys } => {
            let list = match combos(keys) {
                Ok(l) => l,
                Err(e) => return Out::Now(Got::fail(e)),
            };
            let (cfg, locked, front, keys) = (h.cfg().clone(), h.state("locked").as_bool().unwrap_or(false), front.to_string(), keys.clone());
            std::thread::spawn(move || {
                // (the centre moves into the island first and lets the keyboard go)
                std::thread::sleep(SETTLE);
                let class = wait_for(&front, Duration::from_millis(1500));
                if let Some(why) = may_type(&cfg, locked, &class) {
                    return done(Got::fail(why));
                }
                let mut all = true;
                for c in &list {
                    all &= send_keys(c, &class);
                    std::thread::sleep(Duration::from_millis(60));
                }
                done(if all { Got::ok(format!("Pressed {keys} in {class}.")) } else { Got::fail(format!("Hyprland didn't take {keys}.")) })
            });
            Out::Later
        }
        Tool::Shell { command } => {
            let argv = match shell::check(command) {
                shell::Verdict::Ok(a) => a,
                shell::Verdict::Blocked(why) | shell::Verdict::NotAllowed(why) => return Out::Now(Got::fail(why)),
            };
            std::thread::spawn(move || {
                done(match shell::run(&argv) {
                    Ok(out) => Got::ok(out),
                    Err(e) => Got::fail(e),
                })
            });
            Out::Later
        }
        // (the screen: look.rs, streamed; mod.rs runs it)
        Tool::Look { .. } => Out::Now(Got::fail("Looking at the screen isn't available here.")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn c(m: &str, k: &str) -> Combo {
        Combo { mods: m.into(), key: k.into(), paste: false }
    }

    #[test]
    fn keys_as_said() {
        assert_eq!(combos("ctrl+t").unwrap(), [c("CTRL", "T")]);
        assert_eq!(combos("Control T").unwrap(), [c("CTRL", "T")]);
        assert_eq!(combos("ctrl shift t").unwrap(), [c("CTRL SHIFT", "T")]);
        assert_eq!(combos("enter").unwrap(), [c("", "Return")]);
        assert_eq!(combos("down down enter").unwrap(), [c("", "Down"), c("", "Down"), c("", "Return")]);
        assert_eq!(combos("ctrl+c, ctrl+v").unwrap(), [c("CTRL", "C"), c("CTRL", "V")]);
        assert_eq!(combos("select all then copy").unwrap(), [c("CTRL", "A"), c("CTRL", "C")]);
        assert_eq!(combos("alt+f4").unwrap(), [c("ALT", "F4")]);
        assert_eq!(combos("page down").unwrap(), [c("", "Next")]);
        assert!(combos("paste").unwrap()[0].paste);
        assert!(combos("super+l").is_err());
        assert!(combos("ctrl+alt+delete").is_err());
        assert!(combos("ctrl+alt+f2").is_err());
        assert!(combos("ctrl").is_err());
        assert!(combos("").is_err());
        assert!(combos("hyperspace").is_err());
        assert!(combos(&"a ".repeat(20)).is_err());
    }

    #[test]
    fn never_into_a_private_app_or_the_lock_screen() {
        let cfg = serde_json::json!({"ai": {"privateApps": ["org.keepassxc.keepassxc"]}});
        assert!(may_type(&cfg, true, "firefox").is_some());
        assert!(may_type(&cfg, false, "").is_some());
        assert!(may_type(&cfg, false, "org.keepassxc.keepassxc").is_some());
        assert_eq!(may_type(&cfg, false, "firefox"), None);
    }
}
