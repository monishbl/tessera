//! Screenshots, OCR, screen translation, recording and circle to search
//! (shell/services/ScreenTools.qml), plus the screenshot editor's session
//! hand-off (modules/screentools/editor/ScreenshotEditor.qml: the editing
//! itself lives in the Rust surface, which this only sends screenshots to).
//! Region picking happens in the surface; this does the capturing and the
//! follow-up, with the same tools (grim, tesseract, trans, swappy, wl-copy).

use super::service::*;
use super::{files, ocr, util};
use serde_json::{json, Value};
use std::process::{Command, Stdio};
use tessera_core::host::Host;
use tessera_core::services::ai::on_screen::{self, Area, Kept};

/// ScreenGeometry.clip: a rect inside the screen
pub fn clip(r: (f64, f64, f64, f64), w: f64, h: f64) -> (f64, f64, f64, f64) {
    if ![r.0, r.1, r.2, r.3, w, h].iter().all(|v| v.is_finite()) || w <= 0.0 || h <= 0.0 {
        return (0.0, 0.0, 0.0, 0.0);
    }
    let left = r.0.clamp(0.0, w);
    let top = r.1.clamp(0.0, h);
    let right = (r.0 + r.2.max(0.0)).clamp(0.0, w).max(left);
    let bottom = (r.1 + r.3.max(0.0)).clamp(0.0, h).max(top);
    (left, top, right - left, bottom - top)
}

/// ScreenGeometry.integerClip: whole pixels, growing outwards
pub fn integer_clip(r: (f64, f64, f64, f64), w: f64, h: f64) -> (f64, f64, f64, f64) {
    let c = clip(r, w, h);
    let (left, top) = (c.0.floor(), c.1.floor());
    let right = w.floor().min((c.0 + c.2).ceil());
    let bottom = h.floor().min((c.1 + c.3).ceil());
    (left, top, (right - left).max(0.0), (bottom - top).max(0.0))
}

/// ScreenTools.geometry: "x,y wxh" in global coordinates for grim / the recorder
/// Tesseract's data for a language (its code: eng, chi_sim) as this
/// system's package calls it: tesseract-data-eng (Arch), tesseract-ocr-eng
/// (Debian), tesseract-langpack-eng (Fedora, openSUSE)
pub fn tess_data_pkg(family: &str, code: &str) -> String {
    match family {
        "debian" => format!("tesseract-ocr-{}", code.replace('_', "-")),
        "fedora" | "suse" => format!("tesseract-langpack-{code}"),
        _ => format!("tesseract-data-{code}"),
    }
}

/// "#rrggbb", and nothing else
pub fn is_hex(s: &str) -> bool {
    s.len() == 7 && s.starts_with('#') && s[1..].bytes().all(|b| b.is_ascii_hexdigit())
}

pub fn geometry(s: &Screen, r: (f64, f64, f64, f64)) -> String {
    let r = integer_clip(r, s.w, s.h);
    format!("{},{} {}x{}", (s.x + r.0).round() as i64, (s.y + r.1).round() as i64, r.2.round() as i64, r.3.round() as i64)
}

/// The translation's card as it opens, over the area
fn translation_card(scr: &Screen, r: (f64, f64, f64, f64)) -> Value {
    json!({"x": r.0, "y": r.1, "w": r.2, "h": r.3, "screen": scr.name, "source": "", "text": "", "busy": true, "error": ""})
}

impl ScreenSvc {
    pub(super) fn shots_dir() -> String {
        tessera_core::search_index::shots_folder().to_string_lossy().into_owned()
    }

    // ── Selecting ───────────────────────────────────────────────────────
    pub(super) fn select(&mut self, h: &mut Host, mode: &str) {
        if (mode == "record" || mode == "record-window") && self.recording {
            return self.stop(h);
        }
        // (no captures while the screen is locked)
        if self.locked {
            return;
        }
        // (nothing to record with: said now, not after the area is drawn)
        if (mode == "record" || mode == "record-window") && !self.available() {
            return self.no_recorder(h);
        }
        // (a panel it was picked from takes a moment to go: not in the picture)
        self.select_wait = if h.state("open").as_str().is_some_and(|o| !o.is_empty()) { 320 } else { 0 };
        h.ask("panels.closeOpen", json!([]));
        self.selecting_screen = focused(h).map(|s| s.name).unwrap_or_default();
        self.selecting = mode.into();
        self.select_from.clear();
        // (never answered, the overlay off or crashed: ended after a while,
        // so the pointer isn't held to that screen for good)
        self.select_gen += 1;
        util::later(h.sender("ScreenTools"), 180_000, Box::new(SelectTimeout(self.select_gen)));
    }

    pub(super) fn cancel_select(&mut self, _h: &mut Host) {
        self.selecting.clear();
    }

    /// A colour clicked in the Colour mode ("#rrggbb"): copied, and said
    pub(super) fn color_picked(&mut self, hex: &str) {
        self.selecting.clear();
        if is_hex(hex) {
            util::copy_text(hex);
            util::notify("Colour picker", &format!("Copied {hex}"), "");
        }
    }

    /// The overlay is hidden and a region was chosen. `frozen`: the area as
    /// it was when the selector opened (the screen held still), already cut
    /// out; else the live screen is captured now
    pub(super) fn captured(&mut self, h: &mut Host, mode: &str, scr: Option<Screen>, rect: (f64, f64, f64, f64), frozen: Option<(String, Option<Kept>)>) {
        self.selecting.clear();
        let (frozen, kept) = frozen.map_or((None, None), |(f, k)| (Some(f), k));
        let Some(scr) = scr else { return };
        let rect = clip(rect, scr.w, scr.h);
        if rect.2 < 1.0 || rect.3 < 1.0 {
            if let Some(f) = frozen {
                let _ = std::fs::remove_file(f);
            }
            return;
        }
        // Translate (translate-shell sends the text to Google) and Ask AI (the
        // chat's next message can go to a cloud model, picture and all): never
        // with a private app in the area, as Circle to Search (24 Dec; neither
        // asked). A frozen picture's windows were looked at with it; the live
        // screen's are around its capture (run_watched)
        if let (Some(f), Some(k), "translate" | "ask" | "circle" | "lens") = (&frozen, kept, mode) {
            let _ = std::fs::remove_file(f);
            if mode == "translate" {
                self.new_translation(&scr, rect);
            }
            return self.kept_here(mode, k);
        }
        let area = (rect.0 as f32, rect.1 as f32, rect.2 as f32, rect.3 as f32);
        let geo = geometry(&scr, rect);
        let ocr = |s: &Self| match &frozen {
            Some(f) => format!("tesseract {f} stdout -l '{}' 2>/dev/null; s=$?; rm -f {f}; exit $s", s.ocr_lang_arg(), f = util::q(f)),
            None => s.ocr_command(&geo),
        };
        match mode {
            "screenshot" => match &frozen {
                Some(f) => self.shoot_from(h, f),
                None => self.shoot(h, &["-g".into(), geo], true),
            },
            "ocr" => {
                let c = ocr(self);
                self.run(h, "ocr", c)
            }
            "translate" => {
                self.new_translation(&scr, rect);
                let c = ocr(self);
                if frozen.is_some() {
                    self.run(h, "translate", c);
                } else {
                    self.run_watched(h, "translate", c, scr.name.clone(), area);
                }
            }
            // (the whole screen: the display itself, which costs the recorder less)
            "record" | "record-window" if rect == (0.0, 0.0, scr.w, scr.h) => self.start(h, json!({"output": scr.name})),
            "record" | "record-window" => self.start_recording(h, geo),
            // (the script opens it in your browser, says what went wrong, and
            // removes the picture)
            "lens" => match (&frozen, tessera_core::util::asset("shell/assets/scripts/lens-search.sh")) {
                (Some(f), Some(s)) => util::detached(&[&s.to_string_lossy(), f]),
                (f, _) => {
                    if let Some(f) = f {
                        let _ = std::fs::remove_file(f);
                    }
                    util::notify("Screen search", "Couldn't capture the area", "Try again.");
                }
            },
            "ask" | "circle" => match &frozen {
                Some(f) => self.ask_from(h, f, mode),
                None => self.ask_about(h, &["-g".into(), geo], mode, scr.name.clone(), area),
            },
            _ => {}
        }
    }

    fn new_translation(&mut self, scr: &Screen, r: (f64, f64, f64, f64)) {
        self.translation_gen += 1;
        self.translation = Some(translation_card(scr, r));
    }

    /// A job's end that isn't for the translation on show now
    fn stale_translation(&self, kind: &str, gen: u64) -> bool {
        matches!(kind, "translate" | "translated") && gen != self.translation_gen
    }

    /// An area screenshot from the frozen picture (a PNG): moved into Screenshots
    fn shoot_from(&mut self, h: &mut Host, src: &str) {
        let dir = Self::shots_dir();
        let file = format!("{}/Screenshot {}-{}.png", dir, util::stamp(true), util::nonce());
        let kind = if !self.has_editor(h) && h.cfg()["screenshot"]["markup"].as_bool().unwrap_or(false) && util::has("swappy") { "shotMarkup" } else { "shot" };
        // (the copy is best effort: a saved picture is not "failed" because wl-copy is missing)
        let script = format!("mkdir -p {d} && mv -f {s} {f} && {{ wl-copy --type image/png < {f}; echo {f}; }}", d = util::q(&dir), s = util::q(src), f = util::q(&file));
        self.run(h, kind, script);
    }

    /// Ask AI about the frozen picture's area (a JPEG): as ask_about
    fn ask_from(&mut self, h: &mut Host, src: &str, kind: &str) {
        let dir = format!("{}/tessera-ai", util::runtime());
        let file = format!("{}/shot-{}.jpg", dir, tessera_core::util::now_ms());
        let script = format!(
            "umask 077; mkdir -p {d} && find {d} -name 'shot-*.jpg' -mmin +1440 -delete; mv -f {s} {f} && echo {f} && base64 -w0 {f}",
            d = util::q(&dir), s = util::q(src), f = util::q(&file)
        );
        self.run(h, kind, script);
    }

    fn ocr_command(&self, geo: &str) -> String {
        format!("grim -g '{}' - | tesseract stdin stdout -l '{}' 2>/dev/null", geo, self.ocr_lang_arg())
    }

    /// Ask AI about the screen: capture as JPEG, attach to the next chat
    /// message. The pictures stay owner-only in the runtime folder; ones over
    /// a day old go.
    fn ask_about(&mut self, h: &mut Host, args: &[String], kind: &str, output: String, area: Area) {
        let dir = format!("{}/tessera-ai", util::runtime());
        let file = format!("{}/shot-{}.jpg", dir, tessera_core::util::now_ms());
        let a: Vec<String> = args.iter().map(|x| util::q(x)).collect();
        let script = format!(
            "umask 077; mkdir -p {d} && find {d} -name 'shot-*.jpg' -mmin +1440 -delete; grim -t jpeg -q 85 {a} {f} && echo {f} && base64 -w0 {f}",
            d = util::q(&dir), a = a.join(" "), f = util::q(&file)
        );
        self.run_watched(h, kind, script, output, area);
    }

    pub(super) fn ask_screen(&mut self, h: &mut Host) {
        h.ask("panels.closeOpen", json!([]));
        // (that screen only: another one's private app isn't in the picture.
        // None known: every screen is, and so are all their windows)
        let (args, size) = focused(h).map(|s| (vec!["-o".into(), s.name], (s.w, s.h))).unwrap_or((vec![], (1e6, 1e6)));
        // (a moment later: the panel has gone)
        util::later(h.sender("ScreenTools"), 100, Box::new(AskShoot(args, size)));
    }

    pub(super) fn screenshot_screen(&mut self, h: &mut Host) {
        h.ask("panels.closeOpen", json!([]));
        let mon = focused(h).map(|s| s.name);
        util::later(h.sender("ScreenTools"), 100, Box::new(Shoot(mon.map(|m| vec!["-o".into(), m]).unwrap_or_default())));
    }

    /// `area`: an area screenshot, which opens for markup (Swappy) when that's on
    fn shoot(&mut self, h: &mut Host, args: &[String], area: bool) {
        let dir = Self::shots_dir();
        let file = format!("{}/Screenshot {}-{}.png", dir, util::stamp(true), util::nonce());
        let a: Vec<String> = args.iter().map(|x| util::q(x)).collect();
        let kind = if area && !self.has_editor(h) && h.cfg()["screenshot"]["markup"].as_bool().unwrap_or(false) && util::has("swappy") { "shotMarkup" } else { "shot" };
        // (the copy is best effort: a saved picture is not "failed" because wl-copy is missing)
        let script = format!("mkdir -p {d} && grim {a} {f} && {{ wl-copy --type image/png < {f}; echo {f}; }}", d = util::q(&dir), a = a.join(" "), f = util::q(&file));
        self.run(h, kind, script);
    }

    // ── Jobs ────────────────────────────────────────────────────────────
    /// One shell job; its output handled by kind
    pub(super) fn run(&mut self, h: &mut Host, kind: &str, script: String) {
        let (send, kind, gen) = (h.sender("ScreenTools"), kind.to_string(), self.translation_gen);
        std::thread::spawn(move || {
            let out = Command::new("sh").args(["-c", &script]).stdin(Stdio::null()).stderr(Stdio::null()).output();
            let (ok, text) = match out {
                Ok(o) => (o.status.success(), String::from_utf8_lossy(&o.stdout).into_owned()),
                Err(_) => (false, String::new()),
            };
            send(Box::new(JobDone(kind, ok, text, gen)));
        });
    }

    /// A job that pictures `area` of `output` for something that leaves the
    /// computer: the windows there looked at before and after it, its result
    /// only when none is private (on_screen)
    fn run_watched(&mut self, h: &mut Host, kind: &str, script: String, output: String, area: Area) {
        let (send, kind, cfg, gen) = (h.sender("ScreenTools"), kind.to_string(), h.cfg().clone(), self.translation_gen);
        std::thread::spawn(move || {
            let before = on_screen::apps_now(&output);
            let out = Command::new("sh").args(["-c", &script]).stdin(Stdio::null()).stderr(Stdio::null()).output();
            let apps = on_screen::both(before, on_screen::apps_now(&output));
            let (ok, text) = match out {
                Ok(o) => (o.status.success(), String::from_utf8_lossy(&o.stdout).into_owned()),
                Err(_) => (false, String::new()),
            };
            match on_screen::kept_here(&cfg, &apps, area).filter(|_| ok) {
                Some(k) => send(Box::new(KeptHere(kind, text, k, gen))),
                None => send(Box::new(JobDone(kind, ok, text, gen))),
            }
        });
    }

    /// Nothing is sent, and why is said: on the translation's card, else a notification
    fn kept_here(&mut self, kind: &str, k: Kept) {
        if kind == "translate" {
            self.set_translation(json!({"busy": false, "error": k.why()}));
        } else {
            util::notify(if kind == "lens" { "Screen search" } else { "Ask AI" }, "Nothing was sent", k.why());
        }
    }

    fn set_translation(&mut self, patch: Value) {
        // (the card closed while this was being made: it stays closed, 24 Dec)
        let Some(mut t) = self.translation.clone() else { return };
        if let (Some(o), Some(p)) = (t.as_object_mut(), patch.as_object()) {
            for (k, v) in p {
                o.insert(k.clone(), v.clone());
            }
        }
        self.translation = Some(t);
    }

    fn finish(&mut self, h: &mut Host, kind: &str, out: &str) {
        match kind {
            "shot" | "shotMarkup" if !out.trim().is_empty() => {
                let file = out.trim().to_string();
                h.ask("sound", json!(["screenshot"]));
                // (its words, for Search: in the background, later)
                self.index_soon(h);
                if self.has_editor(h) {
                    // floating thumbnail; click it to mark up
                    return self.editor_shot(h, &file);
                }
                // Markup: Swappy edits the saved file (its Save writes it back)
                if kind == "shotMarkup" {
                    return util::detached(&["swappy", "-f", &file, "-o", &file]);
                }
                let m = util::file_manager(h.cfg());
                util::detached(&[
                    "sh", "-c",
                    "a=$(timeout 600 notify-send -a Screenshot -i \"$1\" -A open=Open -A folder='Show in folder' 'Screenshot saved' 'Copied to the clipboard'); [ \"$a\" = open ] && xdg-open \"$1\"; [ \"$a\" = folder ] && ${2:-xdg-open} \"$(dirname \"$1\")\"",
                    "sh", &file, &m,
                ]);
            }
            "ocr" => {
                let text = out.trim();
                if text.is_empty() {
                    return util::notify("Text Capture", "No text found", &format!("Try selecting a larger area with clearer text.{}", self.missing_hint()));
                }
                // (through its input: a text starting with "-", as a list read off the
                // screen, was taken for wl-copy's options and nothing was copied)
                util::copy_text(text);
                let words = text.split_whitespace().count();
                let head: String = text.chars().take(200).collect();
                util::notify("Text Capture", &format!("Copied {} {}", words, if words == 1 { "word" } else { "words" }), &head);
            }
            "translate" => {
                let src = out.trim().split('\n').map(str::trim).collect::<Vec<_>>().join(" ");
                if src.is_empty() {
                    return self.set_translation(json!({"busy": false, "error": "No text found in that area."}));
                }
                self.set_translation(json!({"source": src}));
                let t = h.cfg()["sidebar"]["translateTarget"].as_str().unwrap_or("en").to_string();
                // ("--": text read off the screen that starts with "-" is never an option)
                self.run(h, "translated", format!("trans -brief -no-ansi -t {} -- {}", util::q(&t), util::q(&src)));
            }
            "ask" | "circle" => {
                let Some(nl) = out.find('\n') else { return };
                let path = &out[..nl];
                let scr = if kind == "circle" { self.selecting_screen.clone() } else { focused(h).map(|s| s.name).unwrap_or_default() };
                // the sidebar drawn by tessera-ui: the picture goes to its chat, which reads the file itself
                h.say(json!({"cmd": "tab", "surface": "sidebar", "tab": 0}));
                h.ask("panels.show", json!(["sidebar", scr]));
                h.say(json!({"cmd": "attach", "surface": "sidebar", "path": path, "lens": kind == "circle"}));
            }
            "translated" => self.set_translation(json!({"text": out.trim(), "busy": false})),
            _ => {}
        }
    }

    fn failed(&mut self, _h: &mut Host, kind: &str) {
        if kind == "translate" {
            self.set_translation(json!({"busy": false, "error": "Could not read text from the screen."}));
        }
        match kind {
            "shot" | "shotMarkup" | "ask" | "circle" => util::notify("Screenshot", "Couldn't take the screenshot", &format!("Make sure grim is installed ({}).", tessera_core::util::install_hint("grim", "", ""))),
            "ocr" | "translate" => util::notify("Text Capture", "Couldn't read the screen", &format!("Install Tesseract ({}), then try again.{}", tessera_core::util::install_hint(&format!("tesseract {}", tess_data_pkg("arch", "eng")), &format!("tesseract-ocr {}", tess_data_pkg("debian", "eng")), "tesseract"), self.missing_hint())),
            "translated" => self.set_translation(json!({"busy": false, "error": "Couldn't translate. Check your connection and that translate-shell is installed."})),
            _ => {}
        }
    }

    /// "For text in your language, install tesseract-data-deu."
    fn missing_hint(&self) -> String {
        let fam = tessera_core::util::distro_family();
        let m: Vec<String> = self.ocr_missing.iter().filter(|c| !c.is_empty() && c.chars().all(|x| x.is_ascii_lowercase() || x == '_')).map(|c| tess_data_pkg(fam, c)).collect();
        if m.is_empty() { String::new() } else { format!(" For text in your language, install {}.", m.join(" and ")) }
    }

    // ── OCR languages and installing ────────────────────────────────────
    pub(super) fn list_languages(&mut self, h: &mut Host) {
        if !self.has_tesseract() {
            return;
        }
        let send = h.sender("ScreenTools");
        std::thread::spawn(move || {
            let text = Command::new("tesseract").arg("--list-langs").stdin(Stdio::null()).stderr(Stdio::null()).output().map(|o| String::from_utf8_lossy(&o.stdout).into_owned()).unwrap_or_default();
            // the keyboard layouts (KeyboardLayout.layouts / variants): hyprctl's main keyboard
            let mut layouts = Vec::new();
            if let Ok(d) = tessera_core::services::hypr::request("j/devices") {
                if let Ok(v) = serde_json::from_str::<Value>(&d) {
                    let kb = v["keyboards"].as_array().and_then(|a| a.iter().find(|k| k["main"] == json!(true)).or_else(|| a.first()).cloned()).unwrap_or_default();
                    let (l, var) = (kb["layout"].as_str().unwrap_or("").to_string(), kb["variant"].as_str().unwrap_or("").to_string());
                    let vars: Vec<&str> = var.split(',').collect();
                    for (i, lay) in l.split(',').filter(|s| !s.is_empty()).enumerate() {
                        layouts.push((lay.to_string(), vars.get(i).copied().unwrap_or("").to_string()));
                    }
                }
            }
            send(Box::new(LangList(text, layouts)));
        });
    }

    fn languages_listed(&mut self, text: String, layouts: Vec<(String, String)>) {
        let env: Vec<(&str, String)> = ["LC_ALL", "LC_MESSAGES", "LANG", "LANGUAGE"].iter().map(|k| (*k, std::env::var(k).unwrap_or_default())).collect();
        let (langs, missing) = ocr::pick(&env, &text, &layouts);
        let have = ocr::installed_set(&text);
        self.ocr_langs = langs.join("+");
        self.ocr_missing = missing;
        let w = ocr::wanted(&env, &layouts);
        let mut codes = vec!["eng".to_string()];
        codes.extend(w.into_iter().filter(|c| c != "eng"));
        self.ocr_languages = codes.iter().map(|c| json!({"code": c, "name": ocr::name_of(c), "installed": have.contains(c)})).collect();
    }

    /// Tesseract or a language through Software Update's job (never pacman here)
    pub(super) fn install_ocr(&mut self, h: &mut Host, code: &str) {
        if !self.ocr_installing.is_empty() {
            return;
        }
        self.ocr_installing = if !code.is_empty() && code.chars().all(|c| c.is_ascii_lowercase() || c == '_') { vec![format!("tesseract-data-{code}")] } else { vec!["tesseract".into(), "tesseract-data-eng".into()] };
        self.ocr_install_error.clear();
        h.ask("system.update", json!(["--install", self.ocr_installing.join(",")]));
    }

    pub(super) fn install_done(&mut self, h: &mut Host, ok: bool, why: String) {
        if !self.ocr_installing.is_empty() {
            self.ocr_install_error = if ok { String::new() } else if why.is_empty() { "The install didn't finish.".into() } else { why };
        }
        self.ocr_installing.clear();
        self.forget_tools();
        self.list_languages(h);
    }

    // ── The screenshot editor's session ─────────────────────────────────
    /// ScreenshotEditor.shot: a new screenshot floats in as a thumbnail, or
    /// (thumbnails off) the notification with Edit
    pub(super) fn editor_shot(&mut self, h: &mut Host, file: &str) {
        if !h.cfg()["screenshot"]["thumbnail"].as_bool().unwrap_or(true) {
            let send = h.sender("ScreenTools");
            let file = file.to_string();
            std::thread::spawn(move || {
                let out = Command::new("timeout").args(["600", "notify-send", "-a", "Screenshot", "-i", &file, "-A", "edit=Edit", "-A", "folder=Show in folder", "Screenshot saved", "Copied to the clipboard"]).stdin(Stdio::null()).stderr(Stdio::null()).output();
                let a = out.map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string()).unwrap_or_default();
                send(Box::new(NotifyAction(file, a)));
            });
            return;
        }
        self.to_rust(h, "shot", file, None);
    }

    pub(super) fn open_editor(&mut self, h: &mut Host, file: &str) {
        if !file.is_empty() {
            self.to_rust(h, "edit", file, None);
        }
    }

    // ── Messages ────────────────────────────────────────────────────────
    pub(super) fn on_message(&mut self, h: &mut Host, msg: Box<dyn std::any::Any + Send>) {
        macro_rules! take {
            ($t:ty, $m:ident, $body:expr) => {
                match $m.downcast::<$t>() {
                    Ok(v) => return $body(*v),
                    Err(m) => m,
                }
            };
        }
        // (one or the other: a failed Text Capture said "No text found" first)
        let msg = take!(JobDone, msg, |j: JobDone| {
            if self.stale_translation(&j.0, j.3) {
                return;
            }
            if j.1 {
                self.finish(h, &j.0, &j.2);
            } else {
                self.failed(h, &j.0);
            }
        });
        let msg = take!(KeptHere, msg, |k: KeptHere| {
            // (the picture made for the chat goes: its path is the first line)
            if k.0 != "translate" {
                if let Some(f) = k.1.lines().next().filter(|f| f.starts_with(&format!("{}/tessera-ai/shot-", util::runtime()))) {
                    let _ = std::fs::remove_file(f);
                }
            }
            if !self.stale_translation(&k.0, k.3) {
                self.kept_here(&k.0, k.2)
            }
        });
        let msg = take!(Shoot, msg, |s: Shoot| self.shoot(h, &s.0, false));
        let msg = take!(AskShoot, msg, |s: AskShoot| {
            // (["-o", display]: all of it; none known: can't tell whose windows)
            let output = s.0.get(1).cloned().unwrap_or_default();
            self.ask_about(h, &s.0, "ask", output, (0.0, 0.0, s.1 .0 as f32, s.1 .1 as f32))
        });
        let msg = take!(LangList, msg, |l: LangList| self.languages_listed(l.0, l.1));
        let msg = take!(NotifyAction, msg, |n: NotifyAction| {
            if n.1 == "edit" {
                self.open_editor(h, &n.0);
            } else if n.1 == "folder" {
                files::reveal(h.cfg(), &n.0);
            }
        });
        let msg = take!(Mics, msg, |m: Mics| self.mics = m.0);
        let msg = take!(RecExit, msg, |r: RecExit| self.rec_exited(h, r.0, r.1, r.2));
        let msg = take!(Tick, msg, |t: Tick| self.tick(h, t.0));
        let msg = take!(StartRec, msg, |s: StartRec| self.launch(h, s.0, false, false));
        let msg = take!(DropNow, msg, |d: DropNow| self.drop_now(d.0));
        let msg = take!(RecEscalate, msg, |e: RecEscalate| self.rec_escalate(h, e.0, e.1));
        let msg = take!(ReadDone, msg, |r: ReadDone| self.lt_finished(h, r.0, r.1, r.2));
        let msg = take!(TelHandler, msg, |t: TelHandler| self.tel_handler = t.0);
        let msg = take!(IndexNow, msg, |_| self.index_now(h));
        let msg = take!(SelectTimeout, msg, |t: SelectTimeout| {
            if t.0 == self.select_gen {
                self.selecting.clear();
            }
        });
        let msg = take!(IndexHeld, msg, |_| self.index_held(h));
        let _ = take!(IndexEnded, msg, |_| self.index_ended(h));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_colour_and_nothing_else_is_copied() {
        assert!(is_hex("#1a2B3c"));
        assert!(!is_hex("#1a2b3") && !is_hex("1a2b3c4") && !is_hex("#1a2b3g") && !is_hex("") && !is_hex("#é2b3c"));
    }

    #[test]
    fn tesseract_language_packages_per_distro() {
        assert_eq!(tess_data_pkg("arch", "chi_sim"), "tesseract-data-chi_sim");
        assert_eq!(tess_data_pkg("debian", "chi_sim"), "tesseract-ocr-chi-sim");
        assert_eq!(tess_data_pkg("fedora", "deu"), "tesseract-langpack-deu");
        assert_eq!(tess_data_pkg("", "eng"), "tesseract-data-eng");
    }

    #[test]
    fn regions_stay_on_the_screen() {
        assert_eq!(clip((-10.0, 5.0, 100.0, 50.0), 80.0, 40.0), (0.0, 5.0, 80.0 - 0.0, 35.0));
        assert_eq!(clip((0.0, 0.0, 10.0, 10.0), 0.0, 0.0), (0.0, 0.0, 0.0, 0.0));
        assert_eq!(integer_clip((1.5, 1.5, 2.0, 2.0), 100.0, 100.0), (1.0, 1.0, 3.0, 3.0));
    }

    #[test]
    fn an_earlier_areas_translation_never_lands_on_the_next_ones_card() {
        let scr = Screen { name: "DP-1".into(), x: 0.0, y: 0.0, w: 1920.0, h: 1080.0 };
        let mut s = ScreenSvc::new();
        s.new_translation(&scr, (0.0, 0.0, 100.0, 50.0));
        let first = s.translation_gen;
        assert!(!s.stale_translation("translated", first));
        // (closed, and another area chosen before the first one's answer came)
        s.new_translation(&scr, (300.0, 0.0, 100.0, 50.0));
        assert!(s.stale_translation("translate", first) && s.stale_translation("translated", first));
        assert!(!s.stale_translation("translate", s.translation_gen));
        // (only translations: a text capture's end is always its own)
        assert!(!s.stale_translation("ocr", first));
    }

    #[test]
    fn grim_gets_global_coordinates() {
        let s = Screen { name: "DP-2".into(), x: 1920.0, y: 0.0, w: 1920.0, h: 1080.0 };
        assert_eq!(geometry(&s, (10.0, 20.0, 300.0, 200.0)), "1930,20 300x200");
    }
}
