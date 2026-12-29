//! The main key (Settings → Keyboard, 30 Dec): Super, Alt or Caps Lock, and
//! Alt and Super swapped. hypr/tessera/main-key.lua binds and sets the
//! keyboard options, core's mainkey.rs has the names; this service tries a
//! choice and keeps or drops it. Publishes bus "mainkey" {main, swap, left,
//! capsTaken, altTaken, error}.
//!
//! `mainkey.try ["alt", false]`: in use at once, and the old one back after
//! 20 s unless `mainkey.keep` comes (`.undo`: now). The choice being tried is
//! only a note in the runtime folder with the second it ends; Hyprland reads
//! its config again then by itself, so the old keys come back with the shell
//! gone too. Only a kept one is written to config.json. The lock drops it as
//! well: nobody can answer there. Typing never depends on any of this.
//!   tessera-ui ipc call mainkey status | try <super|alt|caps> [swap] | keep | undo

use super::common::*;
use serde_json::{json, Value};
use std::any::Any;
use tessera_core::host::{Host, Service};
use tessera_core::mainkey::{self, Main, MainKey};

const TRY_SECS: i64 = 20;

/// Your own keyboard options that move Caps Lock, or Alt and Super
/// (main-key.lua leaves them, and its own out): (Caps Lock, Alt and Super)
pub fn taken(options: &str) -> (bool, bool) {
    let all = || options.split(',').map(str::trim).filter(|o| !o.is_empty() && *o != "[[EMPTY]]");
    let caps = all().any(|o| o.contains("caps") && !o.starts_with("shift:") && o != "caps:super");
    let alt = all().any(|o| {
        (o.starts_with("altwin:") && !o.starts_with("altwin:menu") && o != "altwin:prtsc_rwin" && o != "altwin:swap_lalt_lwin") || (o.starts_with("ctrl:") && (o.contains("alt") || o.contains("win")))
    });
    (caps, alt)
}

/// What works of a choice beside the person's own options
pub fn working(k: MainKey, taken: (bool, bool)) -> MainKey {
    MainKey { main: if k.main == Main::Caps && taken.0 { Main::Super } else { k.main }, swap: k.swap && !taken.1 }
}

/// Why a choice can't be tried (None: it can)
pub fn refused(k: MainKey, taken: (bool, bool)) -> Option<&'static str> {
    if k.main == Main::Caps && taken.0 {
        return Some("Your own keyboard options (kb_options in custom.lua) already give Caps Lock another job.");
    }
    if k.swap && taken.1 {
        return Some("Your own keyboard options (kb_options in custom.lua) already move Alt or Super.");
    }
    None
}

/// The note main-key.lua reads
pub fn note_text(k: MainKey, until: i64) -> String {
    json!({"mainKey": k.main.id(), "swapAltSuper": k.swap, "until": until}).to_string()
}

fn note() -> std::path::PathBuf {
    tessera_core::util::xdg("XDG_RUNTIME_DIR", ".cache").join("tessera-main-key-try.json")
}

fn reload() {
    let _ = std::process::Command::new("hyprctl").args(["reload", "config-only"]).stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null()).status();
}

enum M {
    Options(String, bool),
    Countdown(u64),
    Saved(Result<(), String>),
}

#[derive(Default)]
pub struct MainKeyService {
    saved: MainKey,
    /// one being tried, and the seconds left
    trying: Option<(MainKey, i64)>,
    gen: u64,
    taken: (bool, bool),
    /// the names the shortcuts were last said with
    named: MainKey,
    locked: bool,
    error: String,
}

impl MainKeyService {
    fn look(&self, h: &Host) {
        let send = h.sender("MainKey");
        std::thread::spawn(move || {
            let opt = |k: &str| hyprctl_json(&["getoption", k])["str"].as_str().unwrap_or("").to_string();
            let file = opt("input:kb_file");
            send(Box::new(M::Options(opt("input:kb_options"), !file.is_empty() && file != "[[EMPTY]]")));
        });
    }

    fn publish(&mut self, h: &mut Host) {
        let k = self.trying.map_or(self.saved, |t| t.0);
        crate::bus::put("mainkey", json!({"main": k.main.id(), "swap": k.swap, "left": self.trying.map_or(0, |t| t.1), "capsTaken": self.taken.0, "altTaken": self.taken.1, "error": self.error}));
        // (the names on the keys: the shortcuts are said again when they change)
        let works = working(k, self.taken);
        mainkey::set_instead((works != self.saved).then_some(works));
        if std::mem::replace(&mut self.named, works) != works {
            h.ask("input.names", json!([]));
        }
    }

    fn try_out(&mut self, h: &mut Host, next: MainKey) {
        if next == self.trying.map_or(self.saved, |t| t.0) {
            return;
        }
        if next == self.saved {
            return self.undo(h);
        }
        self.error = refused(next, self.taken).unwrap_or_default().into();
        if self.error.is_empty() {
            self.gen += 1;
            self.trying = Some((next, TRY_SECS));
            // (a few seconds more than here: Hyprland's own way back is for
            // when nobody is counting)
            let text = note_text(next, tessera_core::util::now_ms() / 1000 + TRY_SECS + 5);
            tessera_core::cfgfile::FILES.run(move || match tessera_core::util::write_atomic(&note(), text.as_bytes()) {
                Ok(()) => reload(),
                Err(e) => eprintln!("tessera-ui: main key: can't try it: {e}"),
            });
            after(h.sender("MainKey"), 1000, M::Countdown(self.gen));
        }
        self.publish(h);
    }

    fn undo(&mut self, h: &mut Host) {
        if self.trying.take().is_some() {
            self.gen += 1;
            tessera_core::cfgfile::FILES.run(|| {
                let _ = std::fs::remove_file(note());
                reload();
            });
        }
        self.publish(h);
    }

    fn keep(&mut self, h: &mut Host) {
        let Some((k, _)) = self.trying else { return };
        // (no going back while it's written)
        self.gen += 1;
        let send = h.sender("MainKey");
        tessera_core::cfgfile::FILES.run(move || {
            let r = tessera_core::cfgfile::edit_config(move |m| {
                tessera_core::cfgfile::put_path(m, "keyboard.mainKey", json!(k.main.id()));
                tessera_core::cfgfile::put_path(m, "keyboard.swapAltSuper", json!(k.swap));
                true
            });
            send(Box::new(M::Saved(r.map(|_| ()).map_err(|e| e.to_string()))));
        });
    }
}

impl Service for MainKeyService {
    fn name(&self) -> &'static str {
        "MainKey"
    }
    fn calls(&self) -> &'static [&'static str] {
        &["mainkey"]
    }
    fn ipc_targets(&self) -> &'static [&'static str] {
        &["mainkey"]
    }
    fn start(&mut self, h: &mut Host) {
        self.saved = MainKey::of(h.cfg());
        self.named = self.saved;
        // (the shell went while one was tried: nobody counts any more)
        if note().exists() {
            tessera_core::cfgfile::FILES.run(|| {
                let _ = std::fs::remove_file(note());
                reload();
            });
        }
        spawn_hypr_events(&["configreloaded"], h.sender("MainKey"));
        self.publish(h);
        self.look(h);
    }
    fn config_changed(&mut self, h: &mut Host) {
        let k = MainKey::of(h.cfg());
        if k == self.saved {
            return;
        }
        // (kept, or changed by hand, a backup or a reset: bound again)
        self.saved = k;
        if self.trying.is_none() {
            tessera_core::cfgfile::FILES.run(reload);
        }
        self.publish(h);
    }
    fn call(&mut self, h: &mut Host, call: &str, args: &Value) {
        match call.rsplit('.').next().unwrap_or("") {
            "try" => {
                let now = self.trying.map_or(self.saved, |t| t.0);
                self.try_out(h, MainKey { main: args[0].as_str().map_or(now.main, Main::of), swap: args[1].as_bool().unwrap_or(now.swap) });
            }
            "keep" => self.keep(h),
            "undo" => self.undo(h),
            _ => {}
        }
    }
    fn ipc(&mut self, h: &mut Host, _target: &str, func: &str, args: &[String]) -> Option<String> {
        match func {
            "status" => {}
            "try" => {
                let Some(id) = args.first().filter(|a| ["super", "alt", "caps"].contains(&a.as_str())) else { return Some("mainkey try <super|alt|caps> [swap]".into()) };
                self.try_out(h, MainKey { main: Main::of(id), swap: args.get(1).is_some_and(|a| a == "swap") });
            }
            "keep" => self.keep(h),
            "undo" => self.undo(h),
            _ => return Some(format!("mainkey: no function {func} (status, try <super|alt|caps> [swap], keep, undo)")),
        }
        Some(crate::bus::get("mainkey").to_string())
    }
    fn settled(&mut self, h: &mut Host) {
        let locked = h.state("locked").as_bool().unwrap_or(false);
        if locked != self.locked {
            self.locked = locked;
            if locked && self.trying.is_some() {
                self.undo(h);
            }
        }
    }
    fn message(&mut self, h: &mut Host, msg: Box<dyn Any + Send>) {
        let msg = match msg.downcast::<Raw>() {
            Ok(_) => return self.look(h),
            Err(m) => m,
        };
        let Ok(m) = msg.downcast::<M>() else { return };
        match *m {
            M::Options(options, file) => {
                self.taken = if file { (true, true) } else { taken(&options) };
                self.publish(h);
            }
            M::Countdown(g) => {
                let Some(t) = self.trying.as_mut().filter(|_| g == self.gen) else { return };
                t.1 -= 1;
                if t.1 <= 0 {
                    self.undo(h);
                } else {
                    after(h.sender("MainKey"), 1000, M::Countdown(g));
                    self.publish(h);
                }
            }
            M::Saved(Ok(())) => {
                if let Some((k, _)) = self.trying.take() {
                    self.saved = k;
                    // (the config first, then the note away: never a moment with the old keys)
                    tessera_core::cfgfile::FILES.run(|| {
                        let _ = std::fs::remove_file(note());
                        reload();
                    });
                }
                self.publish(h);
            }
            M::Saved(Err(e)) => {
                self.undo(h);
                self.error = format!("Couldn't save the main key ({}). The old one is back.", e.split(" (os").next().unwrap_or(""));
                self.publish(h);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn your_own_options_come_first() {
        assert_eq!(taken(""), (false, false));
        assert_eq!(taken("[[EMPTY]]"), (false, false));
        assert_eq!(taken("grp:alt_shift_toggle,compose:ralt,shift:both_capslock"), (false, false));
        // (what main-key.lua adds isn't yours)
        assert_eq!(taken("caps:super,altwin:swap_lalt_lwin"), (false, false));
        for o in ["caps:escape", "ctrl:nocaps", "grp:caps_toggle", "compose:caps", "lv3:caps_switch"] {
            assert_eq!(taken(o), (true, false), "{o}");
        }
        assert_eq!(taken("terminate:ctrl_alt_bksp, altwin:swap_alt_win"), (false, true));
        assert_eq!(taken("ctrl:swap_lalt_lctl"), (false, true));
        let k = |main, swap| MainKey { main, swap };
        assert!(refused(k(Main::Caps, false), (true, false)).is_some() && refused(k(Main::Alt, true), (false, true)).is_some());
        assert!(refused(k(Main::Alt, false), (true, true)).is_none() && refused(k(Main::Caps, true), (false, false)).is_none());
        assert_eq!(working(k(Main::Caps, true), (true, true)), MainKey::default());
        assert_eq!(working(k(Main::Alt, true), (true, false)), k(Main::Alt, true));
    }

    #[test]
    fn the_note_hyprland_reads() {
        let v: Value = serde_json::from_str(&note_text(MainKey { main: Main::Caps, swap: true }, 1234)).unwrap();
        assert_eq!(v, json!({"mainKey": "caps", "swapAltSuper": true, "until": 1234}));
    }
}
