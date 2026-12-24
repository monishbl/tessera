//! The compositor's keybinds, by name: the GlobalShortcut lists of
//! shell/TesseraShell.qml (`bind = hl.dsp.global("tessera:<name>")`) and
//! modules/osd/Osd.qml (the media keys). Standalone there is no Quickshell to
//! receive Hyprland's global shortcuts, so a bind runs
//!   tessera-ui ipc call shortcut <name>
//! (`shell-ipc.sh call shortcut <name>` does the same); `ask("shortcut", [name])`
//! is the same from a surface. A key with a release bind (dictation, Super)
//! runs `<name>Release` on release (`dictateRelease`, `superTapRelease`).
//!
//! Super alone: pressing it arms Overview (or Spotlight, Settings → Keyboard
//! Shortcuts); letting go within 700 ms acts, unless Super went into a shortcut
//! (`superTapCancel`, from every other Super bind and Super + mouse).

use crate::common::*;
use crate::panels::focused;
use serde_json::{json, Value};
use tessera_core::host::{Host, Service};

/// Panels a shortcut name toggles on the focused display
const PANELS: &[&str] = &["spotlight", "controlCenter", "notificationCenter", "missionControl", "sidebar", "wallpaper", "session", "cheatsheet", "overlay", "keyboard", "clipboard", "launchpad", "quickNote", "screenTools", "overview", "emoji", "textActions"];

/// The layouts Tiling names (`snap-<layout>`: host-desktop wm/tiling.rs layout;
/// the quarters and thirds have no key of their own, Settings offers them, 24 Dec)
const SNAPS: &[&str] = &[
    "left", "right", "top", "bottom", "fill", "center", "topLeft", "topRight", "bottomLeft", "bottomRight", "leftThird", "centerThird", "rightThird", "leftTwoThirds",
    "rightTwoThirds",
];

/// Every other name `run` answers (beside PANELS and snap-*): all of them are
/// registered as Hyprland global shortcuts `tessera:<name>`, as the QML's
/// GlobalShortcut items are (TesseraShell.qml, Osd.qml)
const OTHERS: &[&str] = &[
    "reset", "lock", "reportBug", "appExpose", "showDesktop", "settings", "screenshotScreen", "screenshotRegion", "ocr", "screenTranslate", "record",
    "askScreen", "circleSearch", "circleSearchPointer", "lens", "searchSelection", "darkMode", "caffeine", "replyLatest", "shareSelection", "shelf", "pointerDown", "pointerUp", "dictate",
    "dictateRelease", "dictateEscape", "voice", "voiceRelease", "assistant", "spotlightRelease", "tabs", "pip", "snap-restore", "switcher", "switcherBack", "switcherCommit", "captions", "findPointer", "superTap",
    "superTapCancel", "superTapRelease", "closeFront", "dismiss", "reopenClosed", "nameWindow", "volumeUp", "volumeDown", "volumeMute", "micMute", "brightnessUp", "brightnessDown",
    "minimize", "mediaPlay", "mediaNext", "mediaPrev", "keyboardLayoutNext",
];

/// A name keybinds.lua binds to a key coming up (`release = true`)
pub fn on_release(name: &str) -> bool {
    name.ends_with("Release") || name == "pointerUp"
}

/// The space keys (keybinds.lua's TESSERA_SPACE with dynamic spaces):
/// `space-<op>-<n>` for spaces 1..10 (Super+1 … Super+0) and
/// `space-<op>-next` / `-prev`; the Wm service's `spaces.key` does them
const SPACE_OPS: &[&str] = &["focus", "send", "move", "new", "newmove"];
pub const SPACE_KEYS_UP_TO: i32 = 10;

fn space_names() -> Vec<String> {
    let mut out = Vec::new();
    for op in SPACE_OPS {
        for n in 1..=SPACE_KEYS_UP_TO {
            out.push(format!("space-{op}-{n}"));
        }
        out.push(format!("space-{op}-next"));
        out.push(format!("space-{op}-prev"));
    }
    out
}

/// A space key's op and "N" / "next" / "prev" (None: not one)
pub fn space_key(name: &str) -> Option<(&str, &str)> {
    let (op, arg) = name.strip_prefix("space-")?.rsplit_once('-')?;
    SPACE_OPS.contains(&op).then_some((op, arg))
}

/// The roles keybinds.lua tells the tour's live key caps about (a modifier
/// held or let go: `tourKeyDown-<role>`, `tourKeyUp-<role>`; "mod" is the
/// one $MOD is)
pub const TOUR_KEY_ROLES: &[&str] = &["mod", "super", "ctrl", "alt", "shift"];

fn tour_key_names() -> Vec<String> {
    TOUR_KEY_ROLES.iter().flat_map(|r| [format!("tourKeyDown-{r}"), format!("tourKeyUp-{r}")]).collect()
}

/// A tour key name's role and whether it went down (None: not one)
pub fn tour_key(name: &str) -> Option<(&str, bool)> {
    if let Some(r) = name.strip_prefix("tourKeyDown-") {
        return TOUR_KEY_ROLES.contains(&r).then_some((r, true));
    }
    let r = name.strip_prefix("tourKeyUp-")?;
    TOUR_KEY_ROLES.contains(&r).then_some((r, false))
}

/// How long the tour's guide holds the shortcut it waits for: the caps pop,
/// then the shortcut does what it does. The hold is the shell's own (this
/// service, a timer of its own): the binds are never changed, and the
/// shortcut runs after this whether the tour is there to see it or not
pub const TOUR_POP_MS: u64 = 380;

/// The shortcut the tour's guide waits for now, from the shell's state
/// `tour` ("grab": set only while a task's step waits for it)
pub fn tour_holds(tour: &Value, name: &str) -> bool {
    tour["stage"].as_str() == Some("task") && !name.is_empty() && tour["grab"].as_str() == Some(name)
}

/// The names registered with Hyprland
pub fn names() -> Vec<String> {
    PANELS.iter().map(|p| p.to_string()).chain(SNAPS.iter().map(|l| format!("snap-{l}"))).chain(OTHERS.iter().map(|n| n.to_string())).chain(space_names()).chain(tour_key_names()).collect()
}

/// A shortcut held for the tour's pop, done now
struct Held(String);

/// What a selection's search looks for: the primary selection (the text
/// selected anywhere), else the clipboard's text when nothing is selected;
/// the words run together, at most 400 characters ("": nothing to search)
pub fn selection_words(primary: &str, clipboard: &str) -> String {
    let w = tessera_core::selection::search_words(primary);
    if !w.is_empty() {
        return w;
    }
    tessera_core::selection::search_words(clipboard)
}

/// Search the web for the selected text (Super+Shift+G): the chosen
/// engine's results (Google unless Settings chose another), where links
/// from Tessera open (the quick-look browser unless Settings chose yours);
/// tessera_core::selection, which the text actions' Search uses too
fn search_selection(cfg: &Value) {
    let text = tessera_core::selection::read();
    if !tessera_core::selection::search(cfg, &text) {
        tessera_core::util::notify("Tessera", "edit-find", "low", "Nothing to search for", "Select some text, then press Super+Shift+G.");
    }
}

/// The Lens shortcut: an area picked (slurp), its picture to Google Lens
/// (lens-search.sh, in your browser); never with a private app in it, as
/// Circle to Search (core's on_screen, 24 Dec: it asked nothing)
fn lens(cfg: &Value) {
    use tessera_core::services::ai::on_screen;
    let path = script("lens-search.sh").to_string_lossy().into_owned();
    // (one missing: the script says which, and takes no picture)
    if !["grim", "slurp", "jq", "python3"].iter().all(|t| on_path(t)) {
        return launch_run(&[&path], "lens");
    }
    let out = |c: &str, a: &[&str]| std::process::Command::new(c).args(a).stdin(std::process::Stdio::null()).stderr(std::process::Stdio::null()).output().ok().filter(|o| o.status.success());
    let Some(picked) = out("slurp", &["-f", "%X %Y %w %h %x,%y %wx%h %o"]) else { return };
    let Some((area, geo, output)) = picked_area(&String::from_utf8_lossy(&picked.stdout)) else { return };
    let img = runtime_dir().join(format!("tessera-lens-{}.jpg", now_ms())).to_string_lossy().into_owned();
    let before = on_screen::apps_now(&output);
    let taken = out("grim", &["-t", "jpeg", "-q", "90", "-g", &geo, &img]).is_some();
    let apps = on_screen::both(before, on_screen::apps_now(&output));
    let say = |title: &str, body: &str| tessera_core::util::notify("Screen search", "", "", title, body);
    if !taken {
        let _ = std::fs::remove_file(&img);
        return say("Couldn't capture the area", "Try again.");
    }
    if let Some(k) = on_screen::kept_here(cfg, &apps, area) {
        let _ = std::fs::remove_file(&img);
        return say("Nothing was sent", k.why());
    }
    // (the script removes the picture)
    launch_run(&[&path, &img], "lens");
}

/// slurp's answer in `lens`: the area on its display, the same as grim takes
/// it, and the display (its name last)
fn picked_area(s: &str) -> Option<(tessera_core::services::ai::on_screen::Area, String, String)> {
    let mut f = s.trim().splitn(7, ' ');
    let mut n = || f.next()?.parse::<f32>().ok();
    let area = (n()?, n()?, n()?, n()?);
    let (at, size, output) = (f.next()?, f.next()?, f.next()?);
    Some((area, format!("{at} {size}"), output.to_string()))
}

#[derive(Default)]
pub struct Shortcuts {
    super_down: i64,
    /// the shortcut held for the tour's pop (TOUR_POP_MS)
    held: Option<String>,
    /// the volume the keys last set, and when: a key held down repeats
    /// faster than the sound server answers, so the next step goes on from
    /// here, not from a reading a step behind (brightness: the host's
    /// brightness.step keeps its own level, set at once)
    volume_set: Option<(f64, i64)>,
}

/// How long a level the keys set counts over the readings
const KEY_HOLD_MS: i64 = 600;

/// A step of 5% up or down, never outside 0..1 (Audio.setVolume(volume ± 0.05))
pub fn step(v: f64, d: f64) -> f64 {
    ((v + d) * 1000.0).round().clamp(0.0, 1000.0) / 1000.0
}

/// What the OSD is told when a sound or brightness key is pressed, so it
/// shows on every press: at 100% or 0% (no change, so no reading to show
/// it) and when the key can't do anything (no sound server, no output, no
/// backlight), then with why as its title. None: not such a key
pub fn osd_cue(name: &str, server_up: bool, has_sink: bool, has_source: bool, backlight: bool) -> Option<Value> {
    if name == "brightnessUp" || name == "brightnessDown" {
        let mut v = json!({"key": "brightness"});
        if !backlight {
            v["reason"] = json!("Brightness can't be changed");
        }
        return Some(v);
    }
    let (kind, there, missing) = match name {
        "volumeUp" | "volumeDown" | "volumeMute" => ("volume", has_sink, "No sound output"),
        "micMute" => ("mic", has_source, "No microphone"),
        _ => return None,
    };
    let mut v = json!({"key": kind});
    if !server_up {
        v["reason"] = json!("Sound isn't running");
    } else if !there {
        v["reason"] = json!(missing);
    }
    Some(v)
}

impl Shortcuts {
    /// Audio.setVolume(Audio.volume ± 0.05): unmutes, as the QML's
    fn set_volume(&mut self, h: &Host, d: f64) {
        use tessera_core::services::audio::{send, Cmd, Sound};
        if let Some(dev) = h.st.shell.get::<Sound>().and_then(|s| s.sink().cloned()) {
            let now = now_ms();
            let from = self.volume_set.filter(|(_, t)| now - t < KEY_HOLD_MS).map_or(dev.volume, |(v, _)| v);
            let v = step(from, d);
            self.volume_set = Some((v, now));
            if dev.muted {
                send(Cmd::SinkMute { index: dev.index, muted: false });
            }
            send(Cmd::SinkVolume { index: dev.index, channels: dev.channels.max(1), volume: v });
        }
    }

    fn toggle_mute(h: &Host, mic: bool) {
        use tessera_core::services::audio::{send, Cmd, Sound};
        if let Some(s) = h.st.shell.get::<Sound>() {
            if mic {
                if let Some(d) = s.source() {
                    send(Cmd::SourceMute { index: d.index, muted: !d.muted });
                }
            } else if let Some(d) = s.sink() {
                send(Cmd::SinkMute { index: d.index, muted: !d.muted });
            }
        }
    }

    fn run(&mut self, h: &mut Host, name: &str) {
        // the tour's live key caps: a modifier held or let go (keybinds.lua)
        if let Some((role, down)) = tour_key(name) {
            return h.ask("tour.key", json!([role, down]));
        }
        // the shortcut the tour's guide waits for: the caps pop first, then
        // it runs (held here, never longer than TOUR_POP_MS, tour or not)
        if tour_holds(h.state("tour"), name) && self.held.is_none() {
            self.held = Some(name.to_string());
            h.ask("tour.combo", json!([name]));
            let send = h.sender("Shortcuts");
            let n = name.to_string();
            slint::Timer::single_shot(std::time::Duration::from_millis(TOUR_POP_MS), move || send(Box::new(Held(n))));
            return;
        }
        // (its key let go while it was held: it runs with the press, below)
        if name == "spotlightRelease" && self.held.as_deref() == Some("spotlight") {
            return;
        }
        self.run_now(h, name);
    }

    fn run_now(&mut self, h: &mut Host, name: &str) {
        let screen = focused(h);
        // Super+Space: Search at once, as before; held down, Search fills its
        // hold indicator and becomes the assistant (spotlight lib.rs; let go
        // early, it stays Search). Open, it closes, as before.
        if name == "spotlight" {
            let open = h.state("open").as_str() == Some("spotlight");
            h.ask("panels.toggle", json!([name, screen]));
            if !open {
                h.command("hold", "spotlight", Some(&screen), json!({}));
            }
            return;
        }
        // (the key let go: keybinds.lua binds Space's release, whatever else
        // is down; Search ignores one it isn't holding for)
        if name == "spotlightRelease" {
            return h.command("holdUp", "spotlight", None, json!({}));
        }
        if PANELS.contains(&name) {
            return h.ask("panels.toggle", json!([name, screen]));
        }
        if let Some(layout) = name.strip_prefix("snap-").filter(|l| SNAPS.contains(l)) {
            return h.ask("tiling.snap", json!([layout]));
        }
        if let Some((op, arg)) = space_key(name) {
            return h.ask("wm", json!(["spaces.key", op, arg]));
        }
        match name {
            // (Super+Esc, "close everything if something is stuck": the tour's
            // blur and guide too, host shell tour.rs)
            "reset" => {
                h.ask("panels.reset", json!([]));
                h.ask("tour.act", json!(["escape"]));
            }
            // Super+Q / Alt+F4 while an overlay of ours holds the keyboard
            // (keybinds.lua asks only then): that overlay closes, not the window under it
            // ("dismiss": keybinds.lua's TESSERA_CLOSE, the close shortcuts while a
            // shell overlay holds the keyboard; the QML answers the same name)
            "closeFront" | "dismiss" => h.ask("panels.closeFront", json!([])),
            "lock" => h.ask("lock.lock", json!([])),
            // (screenshot first, then the report page: Settings → Report a Bug)
            "reportBug" => h.ask("bugreport.start", json!([])),
            // App Windows: the focused app's windows
            "appExpose" => {
                let class = h.st.shell.get::<tessera_core::services::hypr::Snapshot>().map(|s| s.window.class.clone()).unwrap_or_default();
                h.ask("panels.appExpose", json!([class, screen]));
            }
            "showDesktop" => h.ask("desktop.showDesktop", json!([])),
            "settings" => h.ask("panels.toggleSettings", json!([])),
            "screenshotScreen" => h.ask("screen.screenshotScreen", json!([])),
            "screenshotRegion" => h.ask("screen.select", json!(["screenshot"])),
            "ocr" => h.ask("screen.select", json!(["ocr"])),
            "screenTranslate" => h.ask("screen.select", json!(["translate"])),
            "record" => h.ask("screen.recordToggle", json!([])),
            "askScreen" => h.ask("screen.select", json!(["ask"])),
            "circleSearch" => h.ask("screen.select", json!(["circle"])),
            // (the trackpad's gesture for it, gestures.lua: it ripples out from the pointer)
            "circleSearchPointer" => h.ask("screen.select", json!(["circle", "pointer"])),
            "lens" => {
                let cfg = h.cfg().clone();
                std::thread::spawn(move || lens(&cfg));
            }
            // Super+Shift+G: the text selected anywhere, searched on the web
            "searchSelection" => {
                let cfg = h.cfg().clone();
                std::thread::spawn(move || search_selection(&cfg));
            }
            "darkMode" => h.ask("system.toggleDarkMode", json!([])),
            "caffeine" => h.ask("system.toggleCaffeine", json!([])),
            "replyLatest" => h.ask("notify.replyLatest", json!([])),
            "shareSelection" => h.ask("share.selection", json!([])),
            // The drop shelf: its shortcut, and the left button going down and up
            "shelf" => h.ask("shelf.toggle", json!([screen])),
            "pointerDown" => h.ask("shelf.pointerDown", json!([])),
            "pointerUp" => h.ask("shelf.pointerUp", json!([])),
            // Dictation: the key going down, and coming back up
            "dictate" => h.ask("dictation.pressed", json!([])),
            "dictateRelease" => h.ask("dictation.released", json!([])),
            // Esc, anywhere (non-consuming: the app still gets it): cancels
            // dictation while it listens or writes, else nothing
            "dictateEscape" => {
                h.ask("dictation.escape", json!([]));
                h.ask("voice.escape", json!([]));
                // (and the assistant, open anywhere, closes: whatever has the keyboard)
                h.ask("assistant.escape", json!([]));
                // (and anything read aloud stops at once)
                h.ask("tts.stop", json!(["esc"]));
            }
            // Voice commands (host/desktop voice.rs): held, or tapped twice
            "voice" => h.ask("voice.pressed", json!([])),
            "voiceRelease" => h.ask("voice.released", json!([])),
            // the assistant: its field in the island opens (pressed again, it closes)
            "assistant" => h.ask("assistant.toggle", json!(["keys"])),
            // Merge windows into tabs, or move a tab out
            "tabs" => {
                let grouped = h.st.shell.get::<tessera_core::services::hypr::Snapshot>().is_some_and(|s| s.window.grouped.len() > 1);
                if grouped {
                    tessera_core::services::hypr::dispatch("hl.dsp.window.move({ out_of_group = true })");
                } else {
                    h.ask("apps.mergeTabs", json!([]));
                }
            }
            "pip" => h.ask("tiling.pip", json!([])),
            "snap-restore" => h.ask("tiling.restore", json!([])),
            // Alt+Tab: step the window switcher, and let go of Alt to commit (Switcher.qml)
            "switcher" => h.ask("switcher.step", json!([1])),
            "switcherBack" => h.ask("switcher.step", json!([-1])),
            "switcherCommit" => h.ask("switcher.commit", json!([])),
            "captions" => h.ask("captions", json!(["toggle"])),
            "findPointer" => h.ask("desktop.findPointer", json!([])),
            // Ctrl+Super+Shift+T: the window closed last, back where it was (host-desktop wm/reopen.rs)
            "reopenClosed" => h.ask("wm", json!(["reopen.last"])),
            "nameWindow" => h.ask("wm", json!(["names.ask"])),
            "superTap" => self.super_down = now_ms(),
            "superTapCancel" => self.super_down = 0,
            "superTapRelease" => {
                let armed = self.super_down > 0 && now_ms() - self.super_down < 700;
                self.super_down = 0;
                if armed {
                    match cfg_str(h.cfg(), "keyboard.superTap", "overview") {
                        "overview" => h.ask("panels.toggle", json!(["overview", screen])),
                        "spotlight" => h.ask("panels.toggle", json!(["spotlight", screen])),
                        _ => {}
                    }
                }
            }
            // (the window in front; it waits in the dock)
            "minimize" => h.ask("apps.minimize", json!([""])),
            // play, next, previous: the player the island shows (or the one
            // picked there), not playerctl's first (host-desktop today/media.rs)
            "mediaPlay" => h.ask("media", json!(["toggle"])),
            "mediaNext" => h.ask("media", json!(["next"])),
            "mediaPrev" => h.ask("media", json!(["previous"])),
            "keyboardLayoutNext" => h.ask("keyboardlayout.next", json!([])),
            // the media keys (Osd.qml)
            "volumeUp" | "volumeDown" => {
                self.set_volume(h, if name == "volumeUp" { 0.05 } else { -0.05 });
                h.ask("sound.play", json!(["volumeKeys"]));
            }
            "volumeMute" => Self::toggle_mute(h, false),
            "micMute" => Self::toggle_mute(h, true),
            // (no backlight: nothing to set; the OSD still says so, below)
            // (the display you're working on: an external monitor through
            // DDC, else the built-in backlight; host brightness.step, GitHub #3)
            "brightnessUp" | "brightnessDown" => h.ask("brightness.step", json!([if name == "brightnessUp" { 0.05 } else { -0.05 }])),
            other => eprintln!("tessera-ui: host: no shortcut {other}"),
        }
        // the OSD shows on every sound and brightness key, whatever the level did
        let snd = h.st.shell.get::<tessera_core::services::audio::Sound>();
        let (up, sink, source) = snd.map_or((false, false, false), |s| (s.up, s.sink().is_some(), s.source().is_some()));
        let backlight = h.st.shell.get::<tessera_core::services::brightness::Backlight>().is_some_and(|b| b.present)
            || h.state("brightnessNow")["external"].as_bool().unwrap_or(false);
        if let Some(cue) = osd_cue(name, up, sink, source, backlight) {
            h.tell("osd", cue);
        }
    }
}

impl Service for Shortcuts {
    fn name(&self) -> &'static str {
        "Shortcuts"
    }
    fn calls(&self) -> &'static [&'static str] {
        &["shortcut"]
    }
    fn ipc_targets(&self) -> &'static [&'static str] {
        &["shortcut"]
    }
    fn start(&mut self, h: &mut Host) {
        h.st.shell.want("hypr");
        h.st.shell.want("audio");
        h.st.shell.want("brightness");
        // (binds say hl.dsp.global("tessera:<name>"): heard on a connection
        // of our own, no process per key press; hypr/tessera/keybinds.lua)
        tessera_core::global_shortcuts::register("tessera", names(), |name, pressed| {
            // (a bind's key going down says "pressed", and a `global` bind's
            // key coming up "released"; the names bound to a release
            // (dictateRelease, superTapRelease, pointerUp) act on what comes)
            if pressed || on_release(name) {
                tessera_core::host::route_ipc(&["shortcut".to_string(), name.to_string()], None);
            }
        });
    }
    fn call(&mut self, h: &mut Host, _call: &str, args: &Value) {
        if let Some(n) = args[0].as_str() {
            self.run(h, n);
        }
    }
    fn ipc(&mut self, h: &mut Host, _target: &str, func: &str, _args: &[String]) -> Option<String> {
        self.run(h, func);
        None
    }
    fn message(&mut self, h: &mut Host, msg: Box<dyn std::any::Any + Send>) {
        let Ok(held) = msg.downcast::<Held>() else { return };
        if self.held.take().as_deref() != Some(held.0.as_str()) {
            return;
        }
        self.run_now(h, &held.0);
        // (Search's hold is for a key still down: it went up during the pop)
        if held.0 == "spotlight" {
            self.run_now(h, "spotlightRelease");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_area_picked_for_lens() {
        assert_eq!(picked_area("10 20 300 200 1930,20 300x200 DP-2\n"), Some(((10.0, 20.0, 300.0, 200.0), "1930,20 300x200".to_string(), "DP-2".to_string())));
        assert_eq!(picked_area(""), None);
        assert_eq!(picked_area("10 20 300 200 1930,20 300x200"), None);
    }

    /// Every Tessera action the default keys use is one this answers (a key
    /// bound to a name nobody registers does nothing, and says nothing)
    #[test]
    fn the_default_keys_name_shortcuts_that_exist() {
        let j: Value = serde_json::from_str(&std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../../../../hypr/tessera/keymap.json")).unwrap()).unwrap();
        let n = names();
        for b in j.as_array().unwrap() {
            for k in ["shell", "release"] {
                if let Some(s) = b["action"][k].as_str() {
                    assert!(n.iter().any(|x| x == s), "{}: {s}", b["id"]);
                }
            }
        }
        for s in ["keyboardLayoutNext", "minimize", "mediaPlay", "mediaNext", "mediaPrev", "snap-topLeft", "snap-rightTwoThirds"] {
            assert!(n.iter().any(|x| x == s), "{s}");
        }
    }

    #[test]
    fn a_selection_is_searched_else_the_clipboard() {
        assert_eq!(selection_words("  water\n lily ", "ignored"), "water lily");
        assert_eq!(selection_words("", "copied words"), "copied words");
        assert_eq!(selection_words(" \n ", "  "), "");
        assert_eq!(selection_words(&"word ".repeat(200), "").chars().count(), 399);
        assert!(names().contains(&"searchSelection".to_string()));
    }

    #[test]
    fn the_tours_keys_and_the_shortcut_it_holds() {
        assert_eq!(tour_key("tourKeyDown-mod"), Some(("mod", true)));
        assert_eq!(tour_key("tourKeyUp-shift"), Some(("shift", false)));
        assert_eq!(tour_key("tourKeyDown-hyper"), None);
        assert_eq!(tour_key("spotlight"), None);
        let n = names();
        assert!(n.iter().any(|x| x == "tourKeyDown-ctrl") && n.iter().any(|x| x == "tourKeyUp-mod"));
        // held only while a task's step waits for exactly that one
        let t = json!({"stage": "task", "grab": "spotlight"});
        assert!(tour_holds(&t, "spotlight"));
        assert!(!tour_holds(&t, "overview"));
        assert!(!tour_holds(&json!({"stage": "cheer", "grab": "spotlight"}), "spotlight"));
        assert!(!tour_holds(&json!({"stage": "task", "grab": ""}), ""));
        assert!(!tour_holds(&Value::Null, "spotlight"), "no tour: never held");
        assert!(TOUR_POP_MS <= 500, "a held key never waits long");
    }

    /// The tour never changes a bind: its key observers in keybinds.lua only
    /// tell (non-consuming, gated by TESSERA_TOUR_KEYS), and nothing in it
    /// unbinds or enters a submap, so a tour that dies leaves every key working
    #[test]
    fn the_tours_key_watch_never_takes_a_key() {
        let lua = std::fs::read_to_string(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../../hypr/tessera/keybinds.lua")).unwrap();
        let at = lua.find("The tour's live key caps").expect("the tour's key observers");
        let block = &lua[at..];
        let block = &block[..block.find("\nend\n").map_or(block.len(), |e| e + 5)];
        assert!(block.contains("TESSERA_TOUR_KEYS"));
        for bind in block.lines().filter(|l| l.contains("hl.bind")) {
            assert!(bind.contains("non_consuming = true"), "{bind}");
        }
        for bad in ["unbind", "submap", "TESSERA_TOUR_KEYS ="] {
            assert!(!block.contains(bad), "{bad} in the tour's key watch");
        }
        assert!(!lua.contains("hl.unbind"), "nothing unbinds a key");
    }

    #[test]
    fn volume_steps_stay_inside_the_range() {
        assert_eq!(step(0.5, 0.05), 0.55);
        assert_eq!(step(0.98, 0.05), 1.0);
        assert_eq!(step(0.02, -0.05), 0.0);
        assert_eq!(step(0.3, -0.05), 0.25);
    }

    #[test]
    fn every_qml_global_shortcut_is_registered() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../../shell");
        let mut qml = std::fs::read_to_string(root.join("TesseraShell.qml")).unwrap();
        qml += &std::fs::read_to_string(root.join("modules/osd/Osd.qml")).unwrap();
        let ours = names();
        let mut seen = 0;
        // (lines left inside a `Shortcut {` / `GlobalShortcut {` block: its name may be on a later line)
        let mut inside = 0;
        for l in qml.lines() {
            let l = l.trim();
            if l.contains("Shortcut {") && !l.starts_with("component") {
                inside = 4;
            }
            if inside == 0 {
                continue;
            }
            inside -= 1;
            // `Shortcut { panel: "x"` and `GlobalShortcut { … name: "x"` (one line or the next)
            for key in ["panel: \"", "name: \""] {
                if let Some(at) = l.find(key) {
                    inside = 0;
                    let n = &l[at + key.len()..];
                    let n = &n[..n.find('"').unwrap()];
                    if n.ends_with('-') || n.is_empty() {
                        continue; // ("snap-" + layout: the snaps, checked below)
                    }
                    seen += 1;
                    assert!(ours.iter().any(|o| o == n), "the QML's shortcut {n} isn't registered");
                }
            }
        }
        assert!(seen > 40, "only {seen} QML shortcuts found");
        assert!(ours.iter().any(|o| o == "snap-left"));
    }

    #[test]
    fn sound_keys_always_tell_the_osd() {
        // a working output: shown, no reason (also at 100%: nothing here looks at the level)
        assert_eq!(osd_cue("volumeUp", true, true, true, true), Some(json!({"key": "volume"})));
        assert_eq!(osd_cue("volumeDown", true, true, false, true), Some(json!({"key": "volume"})));
        assert_eq!(osd_cue("volumeMute", true, true, true, true), Some(json!({"key": "volume"})));
        assert_eq!(osd_cue("micMute", true, true, true, true), Some(json!({"key": "mic"})));
        // nothing to change: still shown, saying why
        assert_eq!(osd_cue("volumeUp", true, false, true, true), Some(json!({"key": "volume", "reason": "No sound output"})));
        assert_eq!(osd_cue("micMute", true, true, false, true), Some(json!({"key": "mic", "reason": "No microphone"})));
        assert_eq!(osd_cue("volumeUp", false, false, false, true), Some(json!({"key": "volume", "reason": "Sound isn't running"})));
        // brightness: shown at the limit too, and with no backlight saying why
        assert_eq!(osd_cue("brightnessUp", true, true, true, true), Some(json!({"key": "brightness"})));
        assert_eq!(osd_cue("brightnessDown", false, false, false, true), Some(json!({"key": "brightness"})));
        assert_eq!(osd_cue("brightnessUp", true, true, true, false), Some(json!({"key": "brightness", "reason": "Brightness can't be changed"})));
        // other keys: no word to the OSD
        assert_eq!(osd_cue("lock", true, true, true, true), None);
    }

    #[test]
    fn space_keys_are_registered_and_read_back() {
        let n = names();
        for k in ["space-focus-1", "space-focus-10", "space-newmove-3", "space-move-next", "space-focus-prev"] {
            assert!(n.iter().any(|x| x == k), "{k}");
        }
        assert_eq!(space_key("space-newmove-3"), Some(("newmove", "3")));
        assert_eq!(space_key("space-focus-next"), Some(("focus", "next")));
        assert_eq!(space_key("space-fly-3"), None);
        assert_eq!(space_key("snap-left"), None);
        // (no clash with the other names)
        let mut sorted = n.clone();
        sorted.sort();
        sorted.dedup();
        assert_eq!(sorted.len(), n.len());
    }

    #[test]
    fn every_panel_shortcut_is_a_panel_name() {
        assert!(PANELS.contains(&"screenTools") && PANELS.contains(&"quickNote"));
        assert!(!PANELS.contains(&"settings")); // (Settings toggles its own window)
    }
}
