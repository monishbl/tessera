//! The small surfaces' bridges to the shell: what each QML module did beside
//! its Rust twin. Welcome (modules/welcome/Welcome.qml), Overlay
//! (modules/overlay/Overlay.qml), Lock and the login intro (modules/lock/Lock.qml,
//! LoginIntro.qml, common/LockFx.qml), the hot corners (modules/hotcorners/HotCorners.qml),
//! the OSD's and the password prompt's IPC (modules/osd/Osd.qml, modules/polkit/Polkit.qml),
//! the background's sunrise (modules/background/Background.qml), Launch.qml's
//! opening of links, FilePicker.qml, Wallpaper.qml's setters, and Settings'
//! "look" and "notify" page groups (modules/settings/RustBridgeLook.qml,
//! RustBridgeNotify.qml).
//!
//! Calls (arguments an array), by prefix:
//!   welcome.mode/wall/pick/later/finish/open   overlay.widget/crosshair/record/pasteImage/fps
//!   hotcorners.run [action, screen]            lock.set [bool] / lock / unlock / sessionStarted / playIntro / ui
//!   launch.open / openLink [url]               picker.pick [{reply, id, folder, multiple, title, start, filter}]
//!   wallpaper.set [path] / openFolder / useSet [set]     background.sun [sunrise, sunset]
//!   osd.preview [kind]  polkit.preview [finger?]  open / reveal [path]  show [panel]

use crate::common::*;
use crate::panels::{drawing, first_output, focused, Model};
use serde_json::{json, Value};
use std::any::Any;
use std::collections::BTreeMap;
use tessera_core::host::{Host, Service};

/// What the settings page groups may change besides their own state
pub struct Ctx<'a> {
    pub panels: &'a mut Model,
}

// ── Wallpaper.qml's setters ─────────────────────────────────────────────────

/// Wallpaper.set: choosing a picture turns dynamic and live wallpapers off
pub fn wallpaper_set(path: &str) {
    set_config("wallpaper.dynamic", json!("off"));
    set_config("wallpaper.live", json!(""));
    set_config("wallpaper.path", json!(path));
}

/// Wallpaper.useSet: a pair (light and dark) or a folder through the day
pub fn wallpaper_use_set(s: &Value) {
    set_config("wallpaper.live", json!(""));
    if s["kind"] == "pair" {
        set_config("wallpaper.lightPath", s["light"].clone());
        set_config("wallpaper.darkPath", s["dark"].clone());
        set_config("wallpaper.dynamic", json!("appearance"));
    } else {
        set_config("wallpaper.dynamicFolder", s["folder"].clone());
        set_config("wallpaper.dynamic", json!("time"));
    }
}

/// The sets in the wallpaper folder (assets/scripts/wallpaper-sets.sh), by
/// name: all of them are your own pictures (no names are put first: Apple's
/// sets an older installer fetched aren't Tessera's, apple-wallpapers.py)
pub fn parse_sets(text: &str) -> Vec<Value> {
    let mut sets: Vec<Value> = text
        .lines()
        .filter(|l| !l.is_empty())
        .filter_map(|l| {
            let mut p = l.split('\t');
            let (kind, name, a, b) = (p.next()?, p.next()?, p.next()?, p.next().unwrap_or(""));
            Some(if kind == "pair" { json!({"kind": kind, "name": name, "light": a, "dark": b, "preview": a}) } else { json!({"kind": kind, "name": name, "folder": a, "preview": b}) })
        })
        .collect();
    sets.sort_by(|x, y| {
        let (nx, ny) = (x["name"].as_str().unwrap_or(""), y["name"].as_str().unwrap_or(""));
        nx.to_lowercase().cmp(&ny.to_lowercase())
    });
    sets
}

/// The welcome screen's wallpapers: the Tahoe set through the day, three of
/// its pictures, and Material's light and dark pair (where it's there)
pub fn welcome_walls(tahoe: &str, material: &str, dark: bool) -> Vec<Value> {
    let mut w = vec![json!({"id": "time", "name": "Through the day", "preview": if tahoe.is_empty() { String::new() } else { format!("{tahoe}/tahoe-dawn.jpg") }})];
    for (n, name) in [("day", "Day"), ("dusk", "Dusk"), ("night", "Night")] {
        let p = if tahoe.is_empty() { String::new() } else { format!("{tahoe}/tahoe-{n}.jpg") };
        w.push(json!({"id": n, "name": name, "preview": p, "path": p}));
    }
    if !material.is_empty() {
        w.push(json!({"id": "material", "name": "Material, light and dark", "preview": format!("{material}/material-{}.jpg", if dark { "dark" } else { "light" }), "light": format!("{material}/material-light.jpg"), "dark": format!("{material}/material-dark.jpg")}));
    }
    w
}

// ── Settings: the "look" and "notify" page groups ───────────────────────────

/// `act` of a page group (cx.ask("look", what, args))
pub fn settings_act(h: &mut Host, ctx: &mut Ctx, group: &str, what: &str, a: &[Value]) {
    let s = |i: usize| a.get(i).and_then(Value::as_str).unwrap_or("").to_string();
    if group == "notify" {
        match what {
            // [sound] (a preview, played even when that sound is off)
            "play" => h.ask("sound.play", json!([s(0), true])),
            // [id] (a sound to log in to: "" is Tessera's own)
            "playStartup" => h.ask("sound.playStartup", json!([s(0)])),
            "focusOn" => h.ask("focus.activate", json!([if s(0).is_empty() { "dnd".to_string() } else { s(0) }, 0, false])),
            "focusOff" => h.ask("focus.deactivate", json!([])),
            "clearAll" => h.ask("notify.clearAll", json!([])),
            "setMode" => {
                if a.get(0).is_some_and(Value::is_string) && a.get(1).is_some_and(Value::is_object) {
                    h.ask("focus.setMode", json!([s(0), a[1]]));
                }
            }
            "addMode" => {
                if !s(0).trim().is_empty() {
                    h.ask("focus.addMode", json!([s(0).trim()]));
                }
            }
            "removeMode" => h.ask("focus.removeMode", json!([s(0)])),
            "restoreMode" => h.ask("focus.restoreMode", json!([a.get(0).cloned().unwrap_or(Value::Null)])),
            "installHyprbars" => h.ask("decorations.installPlugin", json!([])),
            // Settings → Windows → Learned setups: [what, …] (wm/setups.rs)
            "setups" => {
                let what = s(0);
                if ["saveSetup", "forgetSetup", "forgetApp", "neverPlace", "clearLearning"].contains(&what.as_str()) {
                    h.ask(&format!("tiling.{what}"), json!(a.iter().skip(1).collect::<Vec<_>>()));
                }
            }
            other => eprintln!("tessera-ui: host: settings (notify): no act {other}"),
        }
        return;
    }
    match what {
        // (Quick Settings' Edit Controls)
        "editControls" => {
            ctx.panels.settings_open = false;
            ctx.panels.cc_editing = true;
            let (f, first) = (focused(h), first_output(h));
            ctx.panels.show("controlCenter", None, None, None, &f, &first);
        }
        // a picture of the desktop in each; switch-look.sh restarts the shell in it
        "switchLook" => {
            let look = s(0);
            if (look == "glass" || look == "material") && cfg_str(h.cfg(), "appearance.look", "glass") != look {
                set_config("appearance.look", json!(look));
                run_owned(vec!["setsid".into(), "-f".into(), script("switch-look.sh").to_string_lossy().into_owned(), look]);
            }
        }
        "repairShell" => h.ask("look.later", json!([800, "system.repairShell", []])),
        "installEmoji" => h.ask("system.installEmoji", json!([s(0)])),
        // (Build glass: inside the shell, with its progress in Settings: glassbuild.rs)
        "buildPlugin" => h.ask("glassbuild.start", json!([])),
        "glassBuildLog" => h.ask("glassbuild.log", json!([])),
        // (glass needs a new login after a Hyprland update: the power panel)
        "logOut" => h.ask("panels.show", json!(["session", ""])),
        "setWallpaper" => {
            if s(0).starts_with('/') {
                wallpaper_set(&s(0));
            }
        }
        "loginWallpaper" => h.ask("look.loginWallpaper", json!([])),
        "editWidgets" => {
            ctx.panels.settings_open = false;
            ctx.panels.screen = first_output(h);
            ctx.panels.widget_editing = true;
        }
        "shelf" => h.ask("shelf.toggle", json!([])),
        "previewLogin" => h.ask("system.previewLogin", json!([])),
        // Tessera's login screen instead of another, and back (login_screen.rs)
        "loginRefresh" => h.ask("loginscreen.refresh", json!([])),
        "loginSwitch" => h.ask("loginscreen.switch", json!([s(0)])),
        "loginBack" => h.ask("loginscreen.back", json!([])),
        "bootRefresh" => h.ask("system.bootRefresh", json!([])),
        "bootSet" => h.ask("system.bootSet", json!([s(0)])),
        "playIntro" => {
            if !cfg_bool(h.cfg(), "appearance.reduceMotion", false) {
                h.ask("lock.playIntro", json!([]));
            }
        }
        "lock" => h.ask("lock.lock", json!([])),
        other => eprintln!("tessera-ui: host: settings (look): no act {other}"),
    }
}

/// What only the shell knows for the "look" pages (their `cx.feed["look"]`),
/// the part this crate owns; the other host crates add theirs with `settings.feed`
pub fn look_feed(h: &Host) -> Value {
    let cfg = h.cfg();
    let (sunrise, sunset) = tessera_core::wallpaper::sun();
    let tone = h.state("wallpaper.tone").as_str().unwrap_or("").to_string();
    let dark = dark(cfg);
    let accent = if tone.len() >= 7 { tessera_core::theme::snap_accent(&tone, dark) } else { String::new() };
    let screens: Vec<Value> = h
        .st
        .outputs_now()
        .into_iter()
        .map(|(o, name)| {
            let info = h.st.outputs.info(&o);
            let (w, hgt) = info.as_ref().and_then(|i| i.logical_size).unwrap_or((0, 0));
            json!({"name": name, "model": info.as_ref().map(|i| i.model.clone()).unwrap_or_default(), "width": w, "height": hgt})
        })
        .collect();
    // Wallpaper.seed: the colour Material You picks from the picture (core's
    // seed.rs, as the Material look uses it), else the tone; read only in the
    // Material look (its "Wallpaper" swatch), remembered per picture
    let seed = {
        let tone7: String = tone.chars().take(7).collect();
        if !h.st.shell.look.material {
            tone7
        } else if cfg["appearance"]["materialSeed"].as_str().unwrap_or("wallpaper") == "wallpaper" {
            h.st.shell.look.seed.clone() // (the look's own seed is the picture's)
        } else {
            use std::sync::Mutex;
            static LAST: Mutex<Option<(String, Option<String>)>> = Mutex::new(None);
            let pic = cfg["wallpaper"]["path"].as_str().unwrap_or("").to_string();
            let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
            if last.as_ref().map(|l| &l.0) != Some(&pic) {
                // (decoded on a thread, not the UI's: a 4K picture takes 100 ms and
                // more; the tone stands in until the next feed has it)
                *last = Some((pic.clone(), None));
                if !pic.is_empty() {
                    std::thread::spawn(move || {
                        let found = tessera_core::seed::from_picture(std::path::Path::new(&pic));
                        let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
                        if last.as_ref().is_some_and(|l| l.0 == pic) {
                            *last = Some((pic, found));
                        }
                    });
                }
            }
            let found = last.as_ref().and_then(|l| l.1.clone());
            found.unwrap_or(tone7)
        }
    };
    // the core Weather service's reading (the lock page's clock preview; Desktop's footer)
    let weather = h
        .st
        .shell
        .get::<tessera_core::services::weather::Weather>()
        .map(|w| json!({"ready": w.ready, "place": w.place, "temp": w.temp, "condition": w.condition, "error": w.error, "icon": w.icon}))
        .unwrap_or_else(|| json!({"ready": false, "place": "", "temp": 0, "condition": "", "error": "", "icon": "sun"}));
    // The plugin's build (Appearance's "Glass effect is off"); in a sandbox,
    // a made-up state when one is asked for (glassbuild.rs's `fake`)
    let (plugin, plugin_version, glass_build) = match crate::glassbuild::fake(h.state("glassBuild")["fake"].as_str().unwrap_or("")) {
        // (what the button did stays real: Skipped in a sandbox)
        Some((p, v, mut b)) => {
            b["skipped"] = h.state("glassBuild")["skipped"].clone();
            (p, v, b)
        }
        // (the version from the ping itself: the state `glass` is written by
        // another part, maybe after this one heard the plugin was found, and
        // Settings then said "Glass needs rebuilding" of a current one; 24 Dec)
        None => (h.st.shell.plugin, tessera_core::services::hypr::plugin_version(), h.state("glassBuild").clone()),
    };
    json!({
        "glassBuild": glass_build,
        "cooldownGlass": h.state("cooldown.glass"),
        "sunrise": sunrise, "sunset": sunset,
        "path": h.state("wallpaper.path"),
        "seed": seed, "accent": accent, "tone": h.state("wallpaper.tone"),
        "glassPlugin": plugin,
        // (Settings' "Rebuild glass" when the loaded one is older; the
        // Drop shelf's count and Show/Hide: RustBridgeLook.qml's fields)
        "glassPluginVersion": plugin_version,
        "shelfCount": h.state("shelf")["count"].clone(),
        "shelfOpened": h.state("shelf")["opened"].clone(),
        "pickerBusy": h.state("picker.busy"),
        "sets": h.state("wallpaper.sets"),
        "wallDisplays": wall_displays(h),
        "directory": tessera_core::wallpaper::directory(cfg),
        "rootHelper": h.state("look.rootHelper"),
        "loginStatus": h.state("look.loginStatus"),
        "screens": screens,
        "weather": weather
    })
}

/// The connected displays, for a picture each (Settings → Wallpaper): the key
/// `wallpaper.displays` keeps one by, and the name shown
fn wall_displays(h: &Host) -> Value {
    let outs = tessera_core::wallpaper::outputs(&*h.st);
    let mut l: Vec<(String, Value)> = h
        .st
        .outputs_now()
        .into_iter()
        .filter(|(_, n)| !n.starts_with("HEADLESS") && n != "FALLBACK")
        .map(|(o, n)| {
            let model = h.st.outputs.info(&o).map(|i| i.model).unwrap_or_default();
            let built_in = ["eDP", "LVDS", "DSI"].iter().any(|p| n.starts_with(p));
            let label = if built_in { "Built-in display".to_string() } else if model.trim().is_empty() || model == "0x0000" { n.clone() } else { format!("{} ({n})", model.trim()) };
            (n.clone(), json!({"key": tessera_core::wallpaper::display_key(&n, &outs), "label": label}))
        })
        .collect();
    l.sort_by(|a, b| a.0.cmp(&b.0));
    Value::Array(l.into_iter().map(|x| x.1).collect())
}

/// A page group's feed with the other crates' fields on top of this crate's
pub fn merged(mine: Value, others: Option<&Value>) -> Value {
    let mut m = mine;
    if let (Value::Object(m), Some(Value::Object(o))) = (&mut m, others) {
        for (k, v) in o {
            m.insert(k.clone(), v.clone());
        }
    }
    m
}

// ── The service ─────────────────────────────────────────────────────────────

#[derive(Clone)]
enum Msg {
    Timer(&'static str, u64),
    Delayed(String, Value),
    Dirs(String, String),
    Sets(Vec<Value>),
    Picked(Value, Option<Value>),
    LoginStatus(String),
    RootHelper(bool),
}

/// What the welcome owes this person at the shell's start
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WelcomeDue {
    No,
    /// a new person (welcome.done false): the whole flow
    New,
    /// the card mid-way, back after a look switch it made (welcome.step)
    Resume,
    /// someone who had Tessera before, at their first login on a new
    /// release (welcome.seenRelease older): the intro, What's new, the choice
    Update,
    /// shown at two logins and never finished: marked seen, not again
    GiveUp,
}

/// Shown at this many logins at most, to a new person too (an interrupted
/// one comes back at the next login, once more, then it's marked seen: a
/// welcome shut down on came back at every boot, for good, 24 Dec)
pub const RELEASE_TRIES: i64 = 2;

/// The welcome due now. `release`: this build's (build_info::RELEASE);
/// `first_login`: the shell's first start in this session (never mid-session
/// right after the update restarted it)
pub fn welcome_due(cfg: &Value, release: &str, first_login: bool) -> WelcomeDue {
    let w = &cfg["welcome"];
    let enough = first_login && w["releaseTries"].as_i64().unwrap_or(0) >= RELEASE_TRIES;
    if w["step"].as_f64().unwrap_or(-1.0) >= 0.0 {
        return if enough { WelcomeDue::GiveUp } else { WelcomeDue::Resume };
    }
    if !w["done"].as_bool().unwrap_or(false) {
        return if enough { WelcomeDue::GiveUp } else { WelcomeDue::New };
    }
    let seen = w["seenRelease"].as_str().unwrap_or("");
    // (releases are "YYYY.MM": in order as text)
    if !first_login || seen >= release {
        return WelcomeDue::No;
    }
    if enough { WelcomeDue::GiveUp } else { WelcomeDue::Update }
}

/// The release whose welcome was seen, kept beside the settings as well (a
/// settings file that can't be written, was broken and made anew, or is put
/// back by a dotfiles tool at login forgets it, and the welcome came back at
/// every boot)
fn seen_marker() -> std::path::PathBuf {
    state_dir().join("welcome-seen")
}

/// The settings with what `marker` says about the welcome laid over them:
/// seen there is seen, whatever the settings say
pub fn with_marker(cfg: &Value, marker: &str) -> Value {
    let mut w = json!({"welcome": cfg["welcome"].as_object().cloned().unwrap_or_default()});
    let marker = marker.trim();
    if !marker.is_empty() {
        w["welcome"]["done"] = json!(true);
        if cfg["welcome"]["seenRelease"].as_str().unwrap_or("") < marker {
            w["welcome"]["seenRelease"] = json!(marker);
        }
    }
    w
}

/// The welcome's variant of the intro: TESSERA_INTRO (a debug override),
/// else the one kept (welcome.intro), else one at random, kept
pub fn intro_variant(env: Option<&str>, kept: &str, seed: u64) -> (String, bool) {
    if let Some(v) = env.map(str::trim).filter(|v| *v == "J" || *v == "K") {
        return (v.to_string(), false);
    }
    if kept == "J" || kept == "K" {
        return (kept.to_string(), false);
    }
    let mut z = seed.wrapping_add(0x9E37_79B9_7F4A_7C15);
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    ((if (z ^ (z >> 31)) & 1 == 0 { "J" } else { "K" }).to_string(), true)
}

#[derive(Default)]
pub struct Bridges {
    gens: BTreeMap<&'static str, u64>,
    // welcome
    /// the one opening now counts as a login's (welcome.releaseTries)
    w_count: bool,
    w_shown: bool,
    w_step: i64,
    /// someone updating: the intro, What's new, the choice
    w_update: bool,
    w_intro: String,
    /// the welcome tried to open and couldn't draw yet (given up after a few)
    w_waits: u32,
    /// the shell's first start in this session (Sounds marks it after us)
    first_login: bool,
    w_look: String,
    w_where: String,
    tahoe_dir: String,
    material_dir: String,
    // lock (Lock.qml) and what it keeps of LockFx
    /// locked, held, leaving, whose lock it is (Lockstate decides; set_locked runs it)
    lk: Lockstate,
    /// Lock.qml's `veiled`: the lock's veil follows LockFx's steps (the lock part draws it)
    veiled: bool,
    desktop_zero: bool,
    lock_zoom: bool,
    // login intro
    intro_shown: bool,
    intro_playing: bool,
    chimed: bool,
    // background
    sun: Option<(i64, i64)>,
    /// Theme.dark as last seen (Auto follows the sun: when it turns, the
    /// look is read again, as a settings change would)
    dark: Option<bool>,
    // overlay
    image_stamp: i64,
    // wallpaper sets, the root helper, the login screen's status
    sets: Vec<Value>,
    sets_for: String,
    root_helper: bool,
    pub login_status: String,
    picking: bool,
    fps_busy: bool,
    sent_overlay: String,
    // idle notifications (Lock.qml's two IdleMonitors): what each last said
    idle_standby: bool,
    idle_wake: bool,
}

impl Bridges {
    /// Lock.qml's IdleMonitors, stated after every turn (asking again is free):
    /// - 5 minutes alone while charging (lock.standby, not locked, no Caffeine) locks the screen,
    ///   which then shows Bedside Mode 20 s later;
    /// - while the lock is up with a reader or camera on, any input at all (even with the screen
    ///   off, inhibitors not counted) wakes their tries: the lock hears `{"wake": true}`.
    fn idle_watches(&mut self, h: &mut Host) {
        use tessera_core::idle;
        let charging = h.st.shell.get::<tessera_core::services::status::Battery>().is_some_and(|b| b.present && b.charging);
        let standby = cfg_bool(h.cfg(), "lock.standby", true) && charging && !self.lk.locked && !h.state("caffeine.on").as_bool().unwrap_or(false);
        let readers = h.state("fingerprint.lockScreen").as_bool().unwrap_or(false) || h.state("face.lockScreen").as_bool().unwrap_or(false);
        let wake = self.lk.held && !self.lk.leaving && readers;
        h.st.idle_set(idle::STANDBY, standby.then_some((300_000, true)));
        h.st.idle_set(idle::LOCK_WAKE, wake.then_some((500, false)));
        if !standby {
            self.idle_standby = false;
        }
        if !wake {
            self.idle_wake = false;
        }
    }

    fn idle_heard(&mut self, h: &mut Host) {
        use tessera_core::idle;
        let i = h.st.shell.get::<idle::Idle>().cloned().unwrap_or_default();
        // idle and enabled: lock (System.locked = true)
        let standby = i.is(idle::STANDBY);
        if standby && !self.idle_standby {
            self.set_locked(h, true);
        }
        self.idle_standby = standby;
        // input again while locked: the camera looks at once (the lock itself skips it in Bedside Mode)
        let wake = i.is(idle::LOCK_WAKE);
        if self.idle_wake && !wake && self.lk.held && !self.lk.leaving {
            h.tell("lock", json!({"wake": true}));
        }
        self.idle_wake = wake;
    }

    fn later(&mut self, h: &Host, kind: &'static str, ms: u64) {
        let g = self.gens.entry(kind).or_insert(0);
        *g += 1;
        let (gen, send) = (*g, h.sender("Bridges"));
        slint::Timer::single_shot(std::time::Duration::from_millis(ms), move || send(Box::new(Msg::Timer(kind, gen))));
    }

    fn cancel(&mut self, kind: &'static str) {
        *self.gens.entry(kind).or_insert(0) += 1;
    }

    // ── LockFx: the steps the Rust background settles with ──────────────

    fn lockfx(&mut self, h: &mut Host, step: &str, ms: i64) {
        match step {
            "prepare" => self.desktop_zero = true,
            _ => self.desktop_zero = false,
        }
        let at = now_ms();
        let m = json!({"settle": step, "zoom": self.lock_zoom, "ms": ms, "at": at});
        h.tell("background", m.clone());
        h.tell("desktop", m); // (the widgets and icons zoom in with it: LockFx.itemScale)
        // The veil over the windows, dock and menu bar while the lock goes
        // (Lock.qml's lockveil): up with the desktop set back, faded by the
        // same reveal, gone at rest (once its reveal is told, it lowers itself)
        if self.veiled || step == "rest" {
            h.tell("lock", json!({"veil": step, "zoom": self.lock_zoom, "ms": ms}));
            if step != "prepare" {
                self.veiled = false;
            }
        }
    }

    fn unveil(&mut self, h: &mut Host) {
        if self.veiled {
            self.veiled = false;
            h.tell("lock", json!({"veil": "rest"}));
        }
    }

    // ── Lock.qml: lock and unlock, with their transitions ───────────────

    fn set_locked(&mut self, h: &mut Host, locked: bool) {
        let steps = self.lk.set_locked(locked, &cfg_str(h.cfg(), "lock.unlockTransition", "zoom"), self.intro_shown, drawing(h, "lock"));
        self.run_lock(h, steps);
    }

    /// What Lockstate decided, done, in its order
    fn run_lock(&mut self, h: &mut Host, steps: Vec<LockStep>) {
        for step in steps {
            match step {
                LockStep::Locked(locked) => {
                    h.set_state("locked", json!(locked));
                    // (and to System, which sleeps only once the lock is confirmed:
                    // Lock.qml told it; standalone nothing did, so Sleep and the closed-lid
                    // guard waited 3 s, gave up and stayed awake. 17 Nov: a closed laptop
                    // ran 2 hours on battery)
                    h.ask("system.locked", json!([locked]));
                    // (the mark a shell started again while locked finds: `locked_mark`)
                    let mark = locked_mark();
                    if locked {
                        let _ = std::fs::write(&mark, b"");
                    } else {
                        let _ = std::fs::remove_file(&mark);
                    }
                }
                LockStep::CancelLeave => self.cancel("leave"),
                LockStep::FinishIntro => self.finish_intro(h), // (the lock plays its own)
                LockStep::Zoom(z) => self.lock_zoom = z,
                LockStep::Veil => self.veiled = true,
                LockStep::Unveil => self.unveil(h),
                LockStep::Fx(step, ms) => self.lockfx(h, step, ms),
                LockStep::TellLock => self.tell_lock(h),
                LockStep::Later(kind, ms) => self.later(h, kind, ms),
            }
        }
    }

    fn tell_lock(&self, h: &mut Host) {
        let (finger, face) = (h.state("fingerprint.lockScreen").as_bool().unwrap_or(false), h.state("face.lockScreen").as_bool().unwrap_or(false));
        // (faceKind: a regular camera's PAM file asks for a blink too)
        let (kind, device) = (h.state("face.kind").as_str().unwrap_or("ir").to_string(), h.state("face.device").as_str().unwrap_or("").to_string());
        h.tell("lock", json!({"held": self.lk.held && self.lk.rust_lock, "leaving": self.lk.leaving, "finger": finger, "face": face, "faceKind": kind, "faceDevice": device}));
    }

    /// What the lock screen (Rust) says: secure, unlocked, sound, refused
    fn lock_event(&mut self, h: &mut Host, e: &Value) {
        if let Some(secure) = e["secure"].as_bool() {
            h.set_state("lockSecure", json!(secure));
            h.ask("system.lockSecure", json!([secure]));
            if secure && self.lk.locked {
                self.lockfx(h, "rest", 0);
            } else if !secure && !self.lk.locked {
                self.later(h, "reveal", 60);
            }
        }
        let transition = cfg_str(h.cfg(), "lock.unlockTransition", "zoom").to_string();
        let steps = self.lk.unlocked(e, &transition, self.intro_shown, drawing(h, "lock"));
        self.run_lock(h, steps);
        if e["sound"] == "error" {
            h.ask("sound.play", json!(["error"]));
        }
        // (the lock part has already tried again a few times, and told the
        // person; there's no other locker here to hand it to, as Lock.qml
        // had. Nothing covers the screen, so the shell isn't locked either:
        // as a lock undone before it showed. Left "locked", Super+L, the idle
        // and lid locks did nothing until a restart, and sleep was refused)
        if e["refused"] == true && self.lk.rust_lock {
            eprintln!("tessera-ui: lock: the compositor refused the session lock");
            let steps = self.lk.refused(&transition, self.intro_shown, drawing(h, "lock"));
            self.run_lock(h, steps);
        }
    }

    // ── LoginIntro.qml ──────────────────────────────────────────────────

    fn intro_length(&self, h: &Host) -> u64 {
        if material(h.cfg()) { 1000 } else { 1300 }
    }

    fn pace() -> u64 {
        tessera_core::env::var("INTRO_PACE").and_then(|p| p.parse::<f64>().ok()).map_or(1, |p| p.max(1.0) as u64)
    }

    fn arm_intro(&mut self, h: &mut Host) {
        self.lock_zoom = false;
        self.lockfx(h, "prepare", 0); // (fading in: zooming the wallpaper itself redraws every glass surface each frame)
        self.intro_shown = true;
        self.later(h, "introHold", 900);
        if drawing(h, "lock") {
            h.tell("lock", json!({"intro": "arm"}));
        }
    }

    fn maybe_play(&mut self, h: &mut Host) {
        if self.intro_shown && !self.intro_playing && self.chimed {
            self.play_intro(h);
        }
    }

    fn play_intro(&mut self, h: &mut Host) {
        self.cancel("introHold");
        self.intro_playing = true;
        let pace = Self::pace();
        let mat = material(h.cfg());
        self.later(h, "introReveal", (if mat { 150 } else { 350 }) * pace);
        let len = self.intro_length(h) * pace;
        // (a second timer kind for the end: the clock)
        let g = self.gens.entry("introDone").or_insert(0);
        *g += 1;
        let (gen, send) = (*g, h.sender("Bridges"));
        slint::Timer::single_shot(std::time::Duration::from_millis(len), move || send(Box::new(Msg::Timer("introDone", gen))));
        h.tell("lock", json!({"intro": "play", "pace": pace}));
    }

    fn finish_intro(&mut self, h: &mut Host) {
        for k in ["introHold", "introReveal", "introDone"] {
            self.cancel(k);
        }
        self.intro_playing = false;
        self.intro_shown = false;
        h.tell("lock", json!({"intro": "stop"}));
        if !self.lk.locked {
            self.lockfx(h, "rest", 0);
        }
    }

    fn preview_intro(&mut self, h: &mut Host) {
        if self.intro_shown {
            return;
        }
        self.arm_intro(h);
        self.chimed = true;
        self.maybe_play(h);
    }

    // ── Welcome.qml ─────────────────────────────────────────────────────

    fn material_available(&self, h: &Host) -> bool {
        material(h.cfg()) || !self.material_dir.is_empty()
    }

    fn welcome_open(&mut self, h: &mut Host) {
        if self.w_shown {
            return;
        }
        self.w_look = cfg_str(h.cfg(), "appearance.look", "glass").to_string();
        // (back after a look switch picked in the card: at that step)
        self.w_step = cfg_num(h.cfg(), "welcome.step", -1.0).max(0.0) as i64;
        // the intro: one of two, a person's own (chosen once, kept)
        let seed = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos() as u64) ^ ((std::process::id() as u64) << 20);
        let (v, chosen) = intro_variant(std::env::var("TESSERA_INTRO").ok().as_deref(), cfg_str(h.cfg(), "welcome.intro", ""), seed);
        if chosen {
            eprintln!("tessera-ui: welcome: the intro picked for this person: {v}");
            set_config("welcome.intro", json!(v));
        }
        self.w_intro = v;
        // (counted at a login, so an interrupted one comes back once more at
        // most; not each look switch in the card, which restarts the shell)
        if self.w_count {
            self.w_count = false;
            set_config("welcome.releaseTries", json!(cfg_num(h.cfg(), "welcome.releaseTries", 0.0) as i64 + 1));
        }
        let f = focused(h);
        self.w_where = if f.is_empty() { first_output(h) } else { f };
        self.w_shown = true;
        self.tell_welcome(h);
    }

    fn tell_welcome(&self, h: &mut Host) {
        // (the tour waits while the welcome is up: tour.rs)
        h.set_state("welcome.open", json!(self.w_shown));
        if self.w_shown {
            let avail = self.material_available(h);
            h.tell("welcome", json!({"open": true, "screen": self.w_where, "look": self.w_look, "step": self.w_step, "update": self.w_update, "intro": self.w_intro, "materialAvailable": avail, "tahoeDir": self.tahoe_dir, "materialDir": self.material_dir}));
        } else {
            h.tell("welcome", json!({"open": false}));
        }
    }

    /// This release's welcome seen: never shown again for it (Start using,
    /// Take a tour, Set up later, Esc, Super+Esc, or given up)
    fn welcome_seen(&mut self) {
        set_config("welcome.seenRelease", json!(tessera_core::build_info::RELEASE));
        set_config("welcome.releaseTries", json!(0));
        tessera_core::cfgfile::write_later(seen_marker(), format!("{}\n", tessera_core::build_info::RELEASE).into_bytes());
        self.w_update = false;
    }

    fn welcome_finish(&mut self, h: &mut Host) {
        set_config("welcome.done", json!(true));
        set_config("welcome.step", json!(-1));
        self.welcome_seen();
        self.w_shown = false;
        self.tell_welcome(h);
    }

    fn welcome_call(&mut self, h: &mut Host, what: &str, a: &Value) {
        let s = |i: usize| a.get(i).and_then(Value::as_str).unwrap_or("").to_string();
        match what {
            "mode" => {
                if ["light", "dark", "auto"].contains(&s(0).as_str()) {
                    set_config("appearance.mode", json!(s(0)));
                }
            }
            "wall" => {
                let walls = welcome_walls(&self.tahoe_dir, &self.material_dir, dark(h.cfg()));
                if let Some(w) = walls.iter().find(|w| w["id"] == s(0).as_str()) {
                    if w["id"] == "time" {
                        set_config("wallpaper.live", json!(""));
                        set_config("wallpaper.dynamicFolder", json!(""));
                        set_config("wallpaper.dynamic", json!("time"));
                    } else if w["id"] == "material" {
                        wallpaper_use_set(&json!({"kind": "pair", "light": w["light"], "dark": w["dark"]}));
                    } else if let Some(p) = w["path"].as_str().filter(|p| !p.is_empty()) {
                        wallpaper_set(p);
                    }
                }
            }
            "pick" => h.ask("picker.pick", json!([{"title": "Choose a wallpaper", "start": "~/Pictures", "filter": "Images|*.jpg *.jpeg *.png *.webp", "reply": "wallpaper"}])),
            // Set up later: put away for good, the tour too (Settings →
            // About has it), and the scene ends as Start using does
            "later" => {
                if self.w_shown {
                    set_config("welcome.done", json!(true));
                    set_config("welcome.step", json!(-1));
                    self.welcome_seen();
                    self.w_shown = false;
                    self.tell_welcome(h);
                    h.ask("tour.later", json!([]));
                }
            }
            // the last step's choice: ["tour" | "start"] (Take a tour, Start
            // using; tour.rs runs either; the look was picked in the card)
            "finish" => {
                if self.w_shown {
                    h.ask(if s(0) == "tour" { "tour.start" } else { "tour.later" }, json!([]));
                    self.welcome_finish(h);
                }
            }
            // a look picked in the card: [look, step]. Switched at once (the
            // shell restarts behind the look's cover); the card comes back at
            // that step (welcome.step, read at the start)
            "look" => {
                let look = s(0);
                if (look == "glass" || (look == "material" && self.material_available(h))) && look != cfg_str(h.cfg(), "appearance.look", "glass") {
                    let step = a.get(1).and_then(Value::as_i64).unwrap_or(1).max(0);
                    eprintln!("tessera-ui: welcome: the look switched to {look} in the card (back at step {step})");
                    set_config("welcome.step", json!(step));
                    set_config("appearance.look", json!(look));
                    self.w_look = look.clone();
                    run_owned(vec!["setsid".into(), "-f".into(), script("switch-look.sh").to_string_lossy().into_owned(), look]);
                }
            }
            // What Tessera offers, again (the tour's finale card, Settings → About)
            "offers" => {
                h.ask("panels.set", json!(["settingsOpen", false]));
                self.welcome_open(h);
                h.tell("welcome", json!({"step": "offers"}));
            }
            // (Settings -> About's "Show the welcome screen": Panels.welcomeRequested)
            "open" | "request" => {
                h.ask("panels.set", json!(["settingsOpen", false])); // (it opens over everything; Settings would wait behind it)
                self.welcome_open(h);
            }
            "resend" => self.tell_welcome(h),
            // (sandbox only: the start of a login again, for the tests of who sees what)
            "login" if sandboxed() => {
                self.first_login = true;
                self.w_waits = 0;
                self.later(h, "welcome", 300);
            }
            // the card couldn't come on screen: put away as seen (never retried forever)
            "failed" => {
                eprintln!("tessera-ui: welcome: the card failed to open: marked seen, the desktop goes on");
                set_config("welcome.done", json!(true));
                set_config("welcome.step", json!(-1));
                self.welcome_seen();
                self.w_shown = false;
                self.tell_welcome(h);
            }
            other => eprintln!("tessera-ui: host: no welcome.{other}"),
        }
    }

    // ── Overlay.qml ─────────────────────────────────────────────────────

    fn overlay_state(&self, h: &Host) -> Value {
        json!({
            "widgets": overlay_all(), "crosshair": crosshair_state(), "floatingImage": ui_get("floatingImage").as_str().unwrap_or(""),
            "imageStamp": self.image_stamp, "recording": h.state("recording.on").as_bool().unwrap_or(false),
            "notes": state_dir().join("notes.md").to_string_lossy()
        })
    }

    fn tell_overlay(&mut self, h: &mut Host, force: bool) {
        let state = self.overlay_state(h);
        let text = state.to_string();
        if force || text != self.sent_overlay {
            self.sent_overlay = text;
            h.tell("overlay", json!({"state": state}));
        }
    }

    fn overlay_call(&mut self, h: &mut Host, what: &str, a: &Value) {
        let gaming = cfg_bool(h.cfg(), "overlays.gaming", false);
        match what {
            "widget" => {
                let id = a[0].as_str().unwrap_or("");
                let allowed = ["notes", "resources", "recorder", "mixer"].contains(&id) || (gaming && ["image", "crosshair", "fps"].contains(&id));
                let p = &a[1];
                if !allowed || !p.is_object() {
                    return;
                }
                let mut patch = serde_json::Map::new();
                for k in ["open", "pinned", "clickthrough"] {
                    if let Some(b) = p[k].as_bool() {
                        patch.insert(k.into(), json!(b));
                    }
                }
                for k in ["x", "y", "w", "h"] {
                    if let Some(n) = p[k].as_f64().filter(|n| n.is_finite()) {
                        patch.insert(k.into(), json!(n.round() as i64));
                    }
                }
                let mut all = overlay_all();
                let mut w = overlay_widget(id);
                for (k, v) in patch {
                    w[k] = v;
                }
                all[id] = w;
                ui_set("overlay", all);
            }
            "crosshair" => {
                let p = &a[0];
                let mut c = crosshair_state();
                for k in ["enabled", "dot"] {
                    if let Some(b) = p[k].as_bool() {
                        c[k] = json!(b);
                    }
                }
                for k in ["size", "thickness", "gap"] {
                    if let Some(n) = p[k].as_f64().filter(|n| n.is_finite()) {
                        c[k] = json!(n.round() as i64);
                    }
                }
                if let Some(col) = p["color"].as_str().filter(|c| c.len() == 7 && c.starts_with('#') && c[1..].chars().all(|x| x.is_ascii_hexdigit())) {
                    c["color"] = json!(col);
                }
                ui_set("crosshair", c);
            }
            "record" => match a[0].as_str().unwrap_or("") {
                "stop" => h.ask("screen.stopRecording", json!([])),
                "screen" => h.ask("screen.recordScreen", json!([])),
                "area" => h.ask("screen.select", json!(["record"])),
                _ => {}
            },
            "pasteImage" => {
                let file = state_dir().join("floating.png");
                let send = h.sender("Bridges");
                let f = file.to_string_lossy().into_owned();
                run_then(vec!["sh".into(), "-c".into(), "wl-paste --type image/png > \"$1\" && echo ok".into(), "sh".into(), f.clone()], move |_, out| {
                    if out.trim() == "ok" {
                        ui_set("floatingImage", json!(f));
                        send(Box::new(Msg::Delayed("overlay.stamp".into(), json!([]))));
                    }
                });
            }
            // MangoHud's fps_limit (the FPS widget's)
            "fps" => {
                let n = a[0].as_i64().unwrap_or(-1);
                if [0, 30, 60, 90, 120].contains(&n) {
                    run_owned(vec!["sh".into(), "-c".into(), "for f in \"${XDG_CONFIG_HOME:-$HOME/.config}/MangoHud/MangoHud.conf\"; do mkdir -p \"$(dirname \"$f\")\"; touch \"$f\"; if grep -q '^fps_limit=' \"$f\"; then sed -i \"s/^fps_limit=.*/fps_limit=$1/\" \"$f\"; else echo \"fps_limit=$1\" >> \"$f\"; fi; done; pkill -SIGUSR2 -x mangohud 2>/dev/null; true".into(), "sh".into(), n.to_string()]);
                }
            }
            "stamp" => self.image_stamp += 1,
            "resend" => {}
            other => eprintln!("tessera-ui: host: no overlay.{other}"),
        }
        // (the files change under a moment's merge: said again shortly)
        self.later(h, "overlay", 250);
    }

    // ── FilePicker.qml ──────────────────────────────────────────────────

    fn pick(&mut self, h: &mut Host, o: &Value) {
        if self.picking {
            return;
        }
        let home = home().to_string_lossy().into_owned();
        let mut cmd = vec!["python3".to_string(), script("pick-file.py").to_string_lossy().into_owned()];
        let folder = o["folder"].as_bool().unwrap_or(false);
        let multiple = o["multiple"].as_bool().unwrap_or(false) && !folder;
        if folder {
            cmd.push("--folder".into());
        }
        if multiple {
            cmd.push("--multiple".into());
        }
        for (flag, key) in [("--title", "title"), ("--start", "start"), ("--filter", "filter")] {
            if let Some(v) = o[key].as_str().filter(|v| !v.is_empty()) {
                cmd.push(flag.into());
                cmd.push(if key == "start" && v.starts_with('~') { format!("{home}{}", &v[1..]) } else { v.to_string() });
            }
        }
        self.picking = true;
        h.set_state("picker.busy", json!(true));
        // (the tty session's sandboxed folders are dropped for what it starts)
        let mut full = scrub_env();
        full.extend(cmd);
        let (send, o) = (h.sender("Bridges"), o.clone());
        run_then(full, move |code, out| {
            let out = out.trim().to_string();
            let path = if code == 0 && !out.is_empty() {
                if multiple {
                    serde_json::from_str::<Value>(&out).ok().filter(|v| v.as_array().is_some_and(|l| !l.is_empty()))
                } else {
                    Some(json!(out))
                }
            } else {
                None
            };
            send(Box::new(Msg::Picked(o, path)));
        });
    }

    // ── Hot corners ─────────────────────────────────────────────────────

    fn hot_corner(&mut self, h: &mut Host, a: &Value) {
        if self.lk.locked {
            return;
        }
        let action = a[0].as_str().unwrap_or("");
        let screen = a[1].as_str().unwrap_or("");
        match action {
            "overview" | "missionControl" | "notificationCenter" | "launchpad" => h.ask("panels.toggle", json!([action, screen])),
            "desktop" => h.ask("desktop.showDesktop", json!([])),
            // The lock screen turns into StandBy on its own while charging
            "lock" | "standby" => self.set_locked(h, true),
            "quickNote" => h.ask("panels.show", json!(["quickNote", screen])),
            _ => {}
        }
    }

    fn timer(&mut self, h: &mut Host, kind: &'static str) {
        match kind {
            // the lock's content has lifted away: the compositor lets go
            "leave" => {
                let steps = self.lk.leave(drawing(h, "lock"));
                self.run_lock(h, steps);
            }
            "reveal" => {
                if !self.lk.locked && self.desktop_zero {
                    let ms = if cfg_str(h.cfg(), "lock.unlockTransition", "zoom") == "zoom" { 560 } else { 360 };
                    self.lockfx(h, "reveal", ms);
                }
            }
            // once, on a new setup: when the desktop is up and unlocked
            "welcome" => {
                // a new setup, the card mid-way after a look switch it made,
                // or the first login on a new release (welcome_due)
                let seen = std::fs::read_to_string(seen_marker()).unwrap_or_default();
                let due = welcome_due(&with_marker(h.cfg(), &seen), tessera_core::build_info::RELEASE, self.first_login);
                if due == WelcomeDue::GiveUp {
                    eprintln!("tessera-ui: welcome: shown at {RELEASE_TRIES} logins and never finished: marked seen");
                    set_config("welcome.done", json!(true));
                    set_config("welcome.step", json!(-1));
                    self.welcome_seen();
                    return;
                }
                if due == WelcomeDue::No && seen.trim().is_empty() && cfg_bool(h.cfg(), "welcome.done", false) {
                    // (seen before the marker was kept: kept from now on)
                    let r = cfg_str(h.cfg(), "welcome.seenRelease", "").to_string();
                    if !r.is_empty() {
                        tessera_core::cfgfile::write_later(seen_marker(), format!("{r}\n").into_bytes());
                    }
                }
                if due == WelcomeDue::No || self.w_shown {
                    return;
                }
                if !self.lk.locked && drawing(h, "welcome") {
                    self.w_update = due == WelcomeDue::Update;
                    self.w_count = self.first_login;
                    eprintln!("tessera-ui: welcome: opens ({due:?})");
                    self.welcome_open(h);
                } else if due == WelcomeDue::Update && self.w_waits >= 24 {
                    // (two minutes and the welcome can't draw: said, marked seen, never blocking)
                    eprintln!("tessera-ui: welcome: couldn't start What's new: marked seen");
                    self.welcome_seen();
                } else {
                    self.w_waits += 1;
                    self.later(h, "welcome", if due == WelcomeDue::Resume { 300 } else { 5000 });
                }
            }
            // the surfaces are up: what they are told at "ready"
            "initial" => self.resend(h),
            "overlay" => self.tell_overlay(h, false),
            "introHold" => {
                if self.intro_shown && !self.intro_playing {
                    self.play_intro(h);
                }
            }
            "introReveal" => {
                let mat = material(h.cfg());
                self.lockfx(h, "reveal", ((if mat { 800 } else { 900 }) * Self::pace()) as i64);
            }
            "introDone" => self.finish_intro(h),
            _ => {}
        }
    }

    /// Theme.qml's `dark` turned (Auto past sunrise or sunset, or new sun
    /// times that put now on the other side): the look is read again, every
    /// part with it (Msg::ConfigChanged, as for a settings change). `sun`:
    /// times just said, not yet heard by the parts that keep them
    fn daylight(&mut self, h: &mut Host, sun: Option<(i32, i32)>) {
        let dark = match sun {
            Some((r, s)) => tessera_core::wallpaper::dark(h.cfg(), &tessera_core::wallpaper::Day::now(r, s)),
            None => tessera_core::wallpaper::dark_now(h.cfg()),
        };
        if turned(self.dark, dark) {
            let _ = h.st.shell.tx.send(tessera_core::Msg::ConfigChanged);
        }
        self.dark = Some(dark);
    }

    /// What the Rust surfaces are told when they come up (RustUi's `started`)
    fn resend(&mut self, h: &mut Host) {
        self.tell_lock(h);
        self.tell_welcome(h);
        self.tell_overlay(h, true);
        let (r, s) = self.sun.unwrap_or_else(|| {
            let (r, s) = tessera_core::wallpaper::sun();
            (r as i64, s as i64)
        });
        h.tell("background", json!({"sunrise": r, "sunset": s}));
        h.tell("wallpaper", json!({"sunrise": r, "sunset": s}));
    }
}

/// Theme.dark turned since it was last seen (not at the first look)
pub fn turned(was: Option<bool>, now: bool) -> bool {
    was.is_some_and(|w| w != now)
}

/// The variables the tty session sandboxes, dropped for what the shell starts
fn scrub_env() -> Vec<String> {
    if tessera_core::env::var("TTY").as_deref() != Some("1") {
        return Vec::new();
    }
    let mut v = vec!["env".to_string()];
    for k in ["XDG_CONFIG_HOME", "XDG_DATA_HOME", "XDG_STATE_HOME", "XDG_CACHE_HOME", "TESSERA_SANDBOX", "TESSERA_ROOT", "TESSERA_TTY"] {
        v.push("-u".into());
        v.push(k.into());
    }
    v
}

impl Service for Bridges {
    fn name(&self) -> &'static str {
        "Bridges"
    }
    fn calls(&self) -> &'static [&'static str] {
        &["welcome", "overlay", "hotcorners", "lock", "launch", "wallpaper", "picker", "background", "osd", "polkit", "look", "open", "reveal", "show", "menubar", "session"]
    }
    fn ipc_targets(&self) -> &'static [&'static str] {
        &["lock", "loginIntro", "osd", "polkit", "welcome"]
    }
    fn start(&mut self, h: &mut Host) {
        upgrade_config();
        // Apple's wallpapers an older installer fetched go (only those exact
        // files; settings pointing at them go back to the built-in set):
        // assets/scripts/apple-wallpapers.py, a no-op once they're gone
        if !sandboxed() {
            run_owned(vec!["python3".into(), "-I".into(), script("apple-wallpapers.py").to_string_lossy().into_owned()]);
        }
        self.dark = Some(tessera_core::wallpaper::dark_now(h.cfg()));
        self.w_look = cfg_str(h.cfg(), "appearance.look", "glass").to_string();
        // Where the bundled pictures really are (the Material look runs from a folder of links)
        let send = h.sender("Bridges");
        let shell = shell_dir().to_string_lossy().into_owned();
        run_then(
            vec!["sh".into(), "-c".into(), "s=\"$1\"; r=$(dirname \"$(readlink -f \"$s\")\"); for d in \"$s/assets/wallpapers\" \"$r/shell/assets/wallpapers\"; do [ -f \"$d/tahoe-day.jpg\" ] && { printf 'tahoe\\t%s\\n' \"$(dirname \"$(readlink -f \"$d/tahoe-day.jpg\")\")\"; break; }; done; for d in \"$s/assets/wallpapers\" \"$r/material/assets/wallpapers\"; do [ -f \"$d/material-light.jpg\" ] && { printf 'material\\t%s\\n' \"$(dirname \"$(readlink -f \"$d/material-light.jpg\")\")\"; break; }; done; true".into(), "sh".into(), shell],
            move |_, out| {
                let (mut t, mut m) = (String::new(), String::new());
                for l in out.lines() {
                    match l.split_once('\t') {
                        Some(("tahoe", v)) => t = v.to_string(),
                        Some(("material", v)) => m = v.to_string(),
                        _ => {}
                    }
                }
                send(Box::new(Msg::Dirs(t, m)));
            },
        );
        // Tessera's root helper installed? (the login screen's wallpaper goes through it)
        let send = h.sender("Bridges");
        std::thread::spawn(move || {
            let ok = ["/usr/lib/tessera/tessera-root", tessera_core::old_names::ROOT_HELPER].iter().any(|p| std::path::Path::new(p).exists());
            send(Box::new(Msg::RootHelper(ok)));
        });
        self.rescan_sets(h);
        // The login intro: the first start in this session, the setting on (the
        // session's mark is made by Sounds, which starts after this)
        let sig = std::env::var("HYPRLAND_INSTANCE_SIGNATURE").unwrap_or_else(|_| "none".into());
        let started = runtime_dir().join(format!("tessera-session-started-{sig}")).exists();
        self.first_login = !started;
        if !started && !self.lk.locked && cfg_bool(h.cfg(), "lock.loginIntro", false) && !cfg_bool(h.cfg(), "appearance.reduceMotion", false) {
            self.arm_intro(h);
        }
        // (back at once after a look switch picked in the card: the cover is
        // still up, and the card is there when it lifts)
        self.later(h, "welcome", if cfg_num(h.cfg(), "welcome.step", -1.0) >= 0.0 { 400 } else { 2500 });
        self.later(h, "initial", 1000);
        h.set_state("locked", json!(false));
        // The shell before this one ended (a crash, a kill, out of memory)
        // while the screen was locked: lock again at once. Hyprland keeps the
        // session locked and lets this copy take it back
        // (misc:allow_session_lock_restore), instead of its "lockscreen app
        // died" screen until a restart (16 Nov)
        let marked = locked_mark().exists();
        if marked {
            eprintln!("tessera-ui: lock: the shell before ended while locked: locking again");
            tessera_core::health::event("lock", json!({}));
        }
        let steps = self.lk.restore(marked, self.intro_shown, drawing(h, "lock"));
        self.run_lock(h, steps);
        h.set_state("menubar.resources", json!(cfg_bool(h.cfg(), "menubar.resources", false)));
    }
    fn settled(&mut self, h: &mut Host) {
        self.idle_watches(h);
    }
    fn every_second(&mut self, h: &mut Host, n: u64) {
        // (Auto's turn at sunrise and sunset, within 15 s)
        if n % 15 == 0 {
            self.daylight(h, None);
        }
    }
    fn data(&mut self, h: &mut Host, what: std::any::TypeId) {
        if what == std::any::TypeId::of::<tessera_core::idle::Idle>() {
            self.idle_heard(h);
        }
    }
    fn config_changed(&mut self, h: &mut Host) {
        // (the look was just read with the new settings: no second reading)
        self.dark = Some(tessera_core::wallpaper::dark_now(h.cfg()));
        self.rescan_sets(h);
        h.set_state("menubar.resources", json!(cfg_bool(h.cfg(), "menubar.resources", false)));
        self.tell_overlay(h, false);
    }
    fn call(&mut self, h: &mut Host, call: &str, args: &Value) {
        let a = if args.is_array() { args.clone() } else { json!([]) };
        let (prefix, func) = call.split_once('.').unwrap_or((call, ""));
        let s = |i: usize| a.get(i).and_then(Value::as_str).unwrap_or("").to_string();
        match prefix {
            "welcome" => self.welcome_call(h, func, &a),
            "overlay" => self.overlay_call(h, func, &a),
            "hotcorners" => self.hot_corner(h, &a),
            "lock" => match func {
                "set" => self.set_locked(h, a[0].as_bool().unwrap_or(false)),
                "lock" | "" => self.set_locked(h, true),
                "unlock" => self.set_locked(h, false),
                "sessionStarted" => {
                    self.chimed = true;
                    self.maybe_play(h);
                }
                "playIntro" => self.preview_intro(h),
                "ui" => self.lock_event(h, &a[0]),
                "resend" => self.resend(h),
                other => eprintln!("tessera-ui: host: no lock.{other}"),
            },
            // the links a Rust surface opens (https only), and those from outside (web and mail only)
            "launch" => match func {
                "open" => {
                    if s(0).to_ascii_lowercase().starts_with("https://") {
                        launch_open(&s(0));
                    }
                }
                // (a web link where Settings says: tessera-web or your browser)
                "openLink" => {
                    if link_allowed(&s(0)) {
                        open_link(s(0).trim());
                    }
                }
                // [[argv], hold]: a command in the chosen terminal (Launch.terminal)
                "terminal" => {
                    let argv: Vec<String> = a[0].as_array().map(|l| l.iter().filter_map(|x| x.as_str().map(String::from)).collect()).unwrap_or_default();
                    if !argv.is_empty() {
                        launch_terminal(&argv.iter().map(String::as_str).collect::<Vec<_>>(), a.get(1).and_then(Value::as_bool).unwrap_or(false));
                    }
                }
                // [[argv]] (Launch.run: a detached command in its own scope)
                "run" => {
                    let argv: Vec<String> = a[0].as_array().map(|l| l.iter().filter_map(|x| x.as_str().map(String::from)).collect()).unwrap_or_default();
                    if !argv.is_empty() {
                        launch_run(&argv.iter().map(String::as_str).collect::<Vec<_>>(), "run");
                    }
                }
                other => eprintln!("tessera-ui: host: no launch.{other}"),
            },
            "wallpaper" => match func {
                "set" => {
                    if s(0).starts_with('/') {
                        wallpaper_set(&s(0));
                    }
                }
                "useSet" => wallpaper_use_set(&a[0]),
                "openFolder" => launch_open(&tessera_core::wallpaper::directory(h.cfg())),
                other => eprintln!("tessera-ui: host: no wallpaper.{other}"),
            },
            "picker" => self.pick(h, &a[0]),
            // the day's sunrise and sunset (the weather service knows them): the time of day's picture
            "background" => {
                if func == "sun" {
                    let (r, ss) = (a[0].as_i64().unwrap_or(390), a[1].as_i64().unwrap_or(1110));
                    if self.sun != Some((r, ss)) {
                        self.sun = Some((r, ss));
                        h.tell("background", json!({"sunrise": r, "sunset": ss}));
                        h.tell("wallpaper", json!({"sunrise": r, "sunset": ss}));
                        // (Auto by the new times: the look follows once the
                        // parts have them, its reading queued after the tells)
                        self.daylight(h, Some((r as i32, ss as i32)));
                    }
                } else if func == "resend" {
                    self.resend(h);
                }
            }
            "osd" => {
                if func == "preview" {
                    h.tell("osd", json!({"preview": s(0)}));
                }
            }
            "polkit" => {
                if func == "preview" {
                    h.tell("polkit", json!({"preview": true, "finger": a[0].as_bool().unwrap_or(false)}));
                }
            }
            // Settings' "look" page group: the login screen's wallpaper
            "look" => match func {
                "later" => {
                    let ms = a[0].as_u64().unwrap_or(0);
                    let (c, args) = (s(1), a.get(2).cloned().unwrap_or(json!([])));
                    let send = h.sender("Bridges");
                    slint::Timer::single_shot(std::time::Duration::from_millis(ms), move || send(Box::new(Msg::Delayed(c.clone(), args.clone()))));
                }
                "loginWallpaper" => {
                    // (the dev sandbox must not change the real login screen)
                    if sandboxed() {
                        self.login_status = "Sandbox: would copy this wallpaper to the login screen.".into();
                        h.set_state("look.loginStatus", json!(self.login_status));
                    } else {
                        let pic = h.state("wallpaper.path").as_str().unwrap_or("").to_string();
                        let helper = self.root_helper;
                        let send = h.sender("Bridges");
                        let cmd: Vec<String> = if helper {
                            vec!["sh".into(), "-c".into(), format!("h=/usr/lib/tessera/tessera-root; [ -x \"$h\" ] || h={}; exec pkexec \"$h\" \"$@\"", tessera_core::old_names::ROOT_HELPER), "sh".into(), "wallpaper".into(), pic]
                        } else {
                            vec!["sh".into(), "-c".into(), format!("{}exec pkexec cp \"$1\" \"$d/wallpaper.jpg\"", tessera_core::old_names::login_share_pick()), "sh".into(), pic]
                        };
                        run_then(cmd, move |code, _| {
                            send(Box::new(Msg::LoginStatus(if code == 0 { "The login screen now uses this wallpaper.".into() } else if helper { "Didn't change the login screen. Pick a JPEG, PNG or WebP wallpaper and try again.".into() } else { "Didn't change the login screen. Approve the password prompt to try again.".into() })));
                        });
                    }
                }
                other => eprintln!("tessera-ui: host: no look.{other}"),
            },
            "open" | "reveal" => {
                // Files.open / Files.reveal: a path in its default app, or its folder
                if s(0).starts_with('/') {
                    let target = if prefix == "reveal" { std::path::Path::new(&s(0)).parent().map_or(s(0), |p| p.to_string_lossy().into_owned()) } else { s(0) };
                    launch_open(&target);
                }
            }
            "show" => {
                if func.is_empty() && s(0) == "wallpaper" {
                    h.ask("panels.show", json!(["wallpaper"]));
                }
            }
            // the menu bar's pieces that are the state's (resources sampling), and the power menu's choices
            "menubar" | "session" => {}
            other => eprintln!("tessera-ui: host: nothing answers {other}"),
        }
    }
    fn ipc(&mut self, h: &mut Host, target: &str, func: &str, args: &[String]) -> Option<String> {
        let arg = |i: usize| args.get(i).cloned().unwrap_or_default();
        match (target, func) {
            ("lock", "lock") => self.set_locked(h, true),
            // Is it locked? Only asked, nothing changed: the release builder's
            // test checks a lock really locks and unlocks (audit #719)
            ("lock", "state") => return Some(lock_answer(self.lk.locked, self.lk.held, h.state("lockSecure").as_bool().unwrap_or(false)).to_string()),
            // Sandbox only: the sandbox user has no password
            ("lock", "unlock") => {
                if sandboxed() {
                    self.set_locked(h, false);
                }
            }
            // Sandbox only, for films and screenshots (it has no charger, reader or camera)
            ("lock", "demo") => {
                if sandboxed() {
                    h.tell("lock", json!({"demo": arg(0)}));
                }
            }
            ("loginIntro", "play") => self.preview_intro(h),
            ("osd", "preview") => h.tell("osd", json!({"preview": arg(0)})),
            ("polkit", "preview") => h.tell("polkit", json!({"preview": true, "finger": false})),
            ("polkit", "previewFinger") => h.tell("polkit", json!({"preview": true, "finger": true})),
            ("welcome", "open") => self.welcome_open(h),
            ("welcome", "login") => self.welcome_call(h, "login", &json!([])),
            // (the caller is told: `tessera-ui ipc call lock lokc` exits 3, audit #563)
            (t, f) => {
                eprintln!("tessera-ui: host: no ipc {t} {f}");
                tessera_core::host::ipc_unknown();
            }
        }
        None
    }
    fn message(&mut self, h: &mut Host, msg: Box<dyn Any + Send>) {
        let Ok(m) = msg.downcast::<Msg>() else { return };
        match *m {
            Msg::Timer(kind, gen) => {
                if self.gens.get(kind).copied() == Some(gen) {
                    self.timer(h, kind);
                }
            }
            Msg::Delayed(call, args) => {
                if call == "overlay.stamp" {
                    self.image_stamp += 1;
                    self.tell_overlay(h, false);
                } else {
                    h.ask(&call, args);
                }
            }
            Msg::Dirs(t, m) => {
                self.tahoe_dir = t;
                self.material_dir = m;
                if self.w_shown {
                    self.tell_welcome(h);
                }
            }
            Msg::Sets(s) => {
                h.set_state("wallpaper.sets", json!(s));
                self.sets = s;
            }
            Msg::RootHelper(ok) => {
                self.root_helper = ok;
                h.set_state("look.rootHelper", json!(ok));
            }
            Msg::LoginStatus(t) => {
                h.set_state("look.loginStatus", json!(t));
                self.login_status = t;
            }
            Msg::Picked(o, path) => {
                self.picking = false;
                h.set_state("picker.busy", json!(false));
                let Some(path) = path else { return };
                match o["reply"].as_str().unwrap_or("") {
                    "settings" => h.tell("settings", json!({"picked": {"id": o["id"], "path": path}})),
                    "wallpaper" => {
                        if let Some(p) = path.as_str() {
                            wallpaper_set(p);
                        }
                    }
                    // Panels.pickShare: the chosen files go to the share sheet
                    "share" => h.ask("panels.share", json!([path, ""])),
                    // a service that asked: its message gets the answer
                    name if !name.is_empty() => {
                        let name: &'static str = Box::leak(name.to_string().into_boxed_str());
                        h.sender(name)(Box::new(json!({"picked": {"id": o["id"], "path": path}})));
                    }
                    _ => {}
                }
            }
        }
    }
}

impl Bridges {
    fn rescan_sets(&mut self, h: &mut Host) {
        let dir = tessera_core::wallpaper::directory(h.cfg());
        if dir == self.sets_for {
            return;
        }
        self.sets_for = dir.clone();
        let send = h.sender("Bridges");
        run_then(vec![script("wallpaper-sets.sh").to_string_lossy().into_owned(), dir], move |_, out| send(Box::new(Msg::Sets(parse_sets(&out)))));
    }
}

#[cfg(test)]
mod welcome_tests {
    use super::*;

    fn cfg(done: bool, seen: &str, tries: i64) -> Value {
        json!({"welcome": {"done": done, "step": -1, "seenRelease": seen, "releaseTries": tries}})
    }

    #[test]
    fn a_new_person_gets_the_whole_welcome() {
        assert_eq!(welcome_due(&cfg(false, "", 0), "2026.12", true), WelcomeDue::New);
        assert_eq!(welcome_due(&cfg(false, "", 0), "2026.12", false), WelcomeDue::New, "at any start, as before");
        assert_eq!(welcome_due(&json!({}), "2026.12", true), WelcomeDue::New, "no settings yet");
    }

    #[test]
    fn someone_updating_sees_whats_new_once_at_a_login() {
        assert_eq!(welcome_due(&cfg(true, "", 0), "2026.12", true), WelcomeDue::Update);
        assert_eq!(welcome_due(&cfg(true, "2026.11", 0), "2026.12", true), WelcomeDue::Update);
        assert_eq!(welcome_due(&cfg(true, "", 0), "2026.12", false), WelcomeDue::No, "not mid-session after the update's restart");
        // seen: never again for this release; the next one shows its own
        assert_eq!(welcome_due(&cfg(true, "2026.12", 0), "2026.12", true), WelcomeDue::No);
        assert_eq!(welcome_due(&cfg(true, "2026.12", 0), "2027.03", true), WelcomeDue::Update);
        // (a newer one seen than this build: an older build after a newer one)
        assert_eq!(welcome_due(&cfg(true, "2027.03", 0), "2026.12", true), WelcomeDue::No);
    }

    #[test]
    fn seen_stays_seen_when_the_settings_forget() {
        let due = |c: &Value, m: &str| welcome_due(&with_marker(c, m), "2026.12", true);
        // made anew, or put back as it was before the welcome
        assert_eq!(due(&json!({"defaultsVersion": 3, "welcome": {"done": false}}), "2026.12\n"), WelcomeDue::No);
        assert_eq!(due(&json!({}), "2026.12\n"), WelcomeDue::No);
        assert_eq!(due(&Value::Null, "2026.12\n"), WelcomeDue::No);
        // the next release has its own; no marker changes nothing
        assert_eq!(due(&json!({}), "2026.09\n"), WelcomeDue::Update);
        assert_eq!(due(&json!({}), ""), WelcomeDue::New);
        assert_eq!(due(&cfg(true, "2026.12", 0), "2026.09"), WelcomeDue::No);
    }

    #[test]
    fn an_interrupted_one_comes_back_once_more_then_is_marked_seen() {
        // opened once (tries 1) and never finished: the next login shows it again
        assert_eq!(welcome_due(&cfg(true, "", 1), "2026.12", true), WelcomeDue::Update);
        // twice: given up (marked seen by the caller), never again
        assert_eq!(welcome_due(&cfg(true, "", 2), "2026.12", true), WelcomeDue::GiveUp);
        assert_eq!(welcome_due(&cfg(true, "", 9), "2026.12", true), WelcomeDue::GiveUp);
        // a new person's too, begun or midway through a look switch
        assert_eq!(welcome_due(&cfg(false, "", 1), "2026.12", true), WelcomeDue::New);
        assert_eq!(welcome_due(&cfg(false, "", 2), "2026.12", true), WelcomeDue::GiveUp);
        assert_eq!(welcome_due(&json!({"welcome": {"done": false, "step": 1, "releaseTries": 2}}), "2026.12", true), WelcomeDue::GiveUp);
        assert_eq!(welcome_due(&json!({"welcome": {"done": false, "step": 1, "releaseTries": 2}}), "2026.12", false), WelcomeDue::Resume, "a restart in the session");
        // a look switch mid-way (a new person's card): back at its step
        assert_eq!(welcome_due(&json!({"welcome": {"done": false, "step": 1}}), "2026.12", false), WelcomeDue::Resume);
    }

    #[test]
    fn the_intro_one_of_two_kept_and_forced() {
        assert_eq!(intro_variant(Some("K"), "J", 1), ("K".to_string(), false), "the debug override wins");
        assert_eq!(intro_variant(Some("x"), "J", 1), ("J".to_string(), false), "a bad override: the kept one");
        assert_eq!(intro_variant(None, "K", 1), ("K".to_string(), false));
        let picks: Vec<String> = (0..40).map(|s| intro_variant(None, "", s).0).collect();
        assert!(picks.iter().any(|p| p == "J") && picks.iter().any(|p| p == "K"));
        assert!(intro_variant(None, "", 3).1, "a new pick is kept");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_lock_mark_is_systems_path_and_never_a_shared_tmp() {
        assert_eq!(locked_mark_for(Some("/run/user/7".into()), Some("abc".into()), 7), std::path::PathBuf::from("/run/user/7/tessera-locked-abc"));
        assert_eq!(locked_mark_for(None, None, 1000), std::path::PathBuf::from("/run/user/1000/tessera-locked-none"));
        assert_eq!(locked_mark_for(Some(String::new()), Some(String::new()), 1000), std::path::PathBuf::from("/run/user/1000/tessera-locked-none"));
    }

    #[test]
    fn auto_turns_the_look_only_when_dark_changes() {
        assert!(!turned(None, true) && !turned(None, false));
        assert!(!turned(Some(true), true) && !turned(Some(false), false));
        assert!(turned(Some(true), false) && turned(Some(false), true));
        // (Auto by the sun told: light between sunrise and sunset)
        let auto = json!({"appearance": {"mode": "auto"}});
        let at = |minute| tessera_core::wallpaper::dark(&auto, &tessera_core::wallpaper::Day { minute, sunrise: 420, sunset: 1020 });
        assert!(at(400) && !at(420) && !at(1019) && at(1020));
    }

    #[test]
    fn sets_come_by_name() {
        let text = "pair\tZebra\t/w/Zebra Light.jpg\t/w/Zebra Dark.jpg\ntime\tApple\t/w/Apple\t/w/Apple/1.jpg\npair\tSonoma\t/w/Sonoma Light.jpg\t/w/Sonoma Dark.jpg\npair\tbeach\t/w/beach Light.jpg\t/w/beach Dark.jpg\n";
        let sets = parse_sets(text);
        let names: Vec<&str> = sets.iter().map(|s| s["name"].as_str().unwrap()).collect();
        // (no macOS names put first any more)
        assert_eq!(names, vec!["Apple", "beach", "Sonoma", "Zebra"]);
        assert_eq!(sets[1]["light"], "/w/beach Light.jpg");
        assert_eq!(sets[0]["folder"], "/w/Apple");
        assert_eq!(sets[0]["preview"], "/w/Apple/1.jpg");
    }

    #[test]
    fn the_welcome_walls() {
        let w = welcome_walls("/t", "/m", true);
        assert_eq!(w.len(), 5);
        assert_eq!(w[0]["preview"], "/t/tahoe-dawn.jpg");
        assert_eq!(w[4]["preview"], "/m/material-dark.jpg");
        assert_eq!(welcome_walls("/t", "", false).len(), 4);
        // nothing found yet: no pictures to preview
        assert_eq!(welcome_walls("", "", false)[1]["path"], "");
    }

    #[test]
    fn a_page_group_feed_takes_the_other_crates_fields() {
        let m = merged(json!({"a": 1, "b": 2}), Some(&json!({"b": 3, "c": 4})));
        assert_eq!(m, json!({"a": 1, "b": 3, "c": 4}));
        assert_eq!(merged(json!({"a": 1}), None), json!({"a": 1}));
    }

    #[test]
    fn the_locked_mark_has_one_name() {
        let run = std::path::Path::new("/run/user/1000");
        assert_eq!(locked_mark_in(run, Some("abc_123")), run.join("tessera-locked-abc_123"));
        // unset or empty: "none", as System, the QML and keep-shell.sh name it
        assert_eq!(locked_mark_in(run, None), run.join("tessera-locked-none"));
        assert_eq!(locked_mark_in(run, Some("")), run.join("tessera-locked-none"));
    }

    #[test]
    fn unlocking_lets_go_only_after_the_lift() {
        // not held yet: only the reveal (nothing to let go)
        assert_eq!(unlock_step(false, "zoom"), UnlockStep::Reveal);
        assert_eq!(unlock_step(false, "none"), UnlockStep::Reveal);
        // held: "none" lets go at once; the others lift first ("leave" lets go)
        assert_eq!(unlock_step(true, "none"), UnlockStep::Instant);
        assert_eq!(unlock_step(true, "zoom"), UnlockStep::Lift { zoom: true });
        assert_eq!(unlock_step(true, "fade"), UnlockStep::Lift { zoom: false });
    }

    /// A fake Bridges for Lockstate: what its steps did (the shell state,
    /// the mark, what the lock part was told, the timers)
    #[derive(Default)]
    struct Rec {
        state: Option<bool>,
        mark: bool,
        told: Vec<(bool, bool)>, // (held by the Rust lock, leaving)
        timers: Vec<&'static str>,
        fx: Vec<&'static str>,
        veiled: bool,
    }

    impl Rec {
        fn run(&mut self, lk: &Lockstate, steps: Vec<LockStep>) {
            for s in steps {
                match s {
                    LockStep::Locked(l) => {
                        self.state = Some(l);
                        self.mark = l;
                    }
                    LockStep::TellLock => self.told.push((lk.held && lk.rust_lock, lk.leaving)),
                    LockStep::Later(k, _) => self.timers.push(k),
                    LockStep::Fx(f, _) => self.fx.push(f),
                    LockStep::Veil => self.veiled = true,
                    LockStep::Unveil => self.veiled = false,
                    LockStep::CancelLeave | LockStep::FinishIntro | LockStep::Zoom(_) => {}
                }
            }
        }
    }

    #[test]
    fn locked_again_inside_the_lift_takes_a_password_again() {
        // (audit #201: the lock part stayed "leaving" and ignored every password)
        let (mut lk, mut r) = (Lockstate::default(), Rec::default());
        let s = lk.set_locked(true, "zoom", false, true);
        r.run(&lk, s);
        let s = lk.unlocked(&json!({"unlocked": true}), "zoom", false, true);
        r.run(&lk, s);
        assert!(lk.leaving && lk.held);
        let s = lk.set_locked(true, "zoom", false, true);
        r.run(&lk, s);
        assert!(lk.locked && lk.held && !lk.leaving);
        assert_eq!(r.told.last(), Some(&(true, false)), "told it isn't leaving");
        assert!(!r.veiled);
        assert_eq!(r.fx.last(), Some(&"rest"));
    }

    #[test]
    fn asked_whether_it_is_locked() {
        assert_eq!(lock_answer(true, true, true), "locked");
        assert_eq!(lock_answer(false, false, false), "unlocked");
        // asked for but the compositor hasn't said so yet (or refused)
        assert_eq!(lock_answer(true, true, false), "locking");
        assert_eq!(lock_answer(true, false, false), "locking");
        // the lift, or the compositor still holding it
        assert_eq!(lock_answer(false, true, true), "unlocking");
        assert_eq!(lock_answer(false, false, true), "unlocking");
        // through a real lock and unlock
        let mut lk = Lockstate::default();
        lk.set_locked(true, "zoom", false, true);
        assert_eq!(lock_answer(lk.locked, lk.held, true), "locked");
        lk.unlocked(&json!({"unlocked": true}), "zoom", false, true);
        assert_eq!(lock_answer(lk.locked, lk.held, true), "unlocking");
        lk.leave(true);
        assert_eq!(lock_answer(lk.locked, lk.held, false), "unlocked");
    }

    #[test]
    fn a_lock_holds_marks_and_lets_go_only_after_the_lift() {
        let (mut lk, mut r) = (Lockstate::default(), Rec::default());
        // lock: held at once, by the Rust lock, the mark written
        let s = lk.set_locked(true, "zoom", false, true);
        r.run(&lk, s);
        assert!(lk.locked && lk.held && lk.rust_lock);
        assert_eq!((r.state, r.mark), (Some(true), true));
        assert_eq!(r.told, [(true, false)]);
        assert_eq!(r.fx, ["rest"]);
        // locking again does nothing
        assert!(lk.set_locked(true, "zoom", false, true).is_empty());
        // unlocked by the lock part: the lift, still held until "leave"
        let s = lk.unlocked(&json!({"unlocked": true}), "zoom", false, true);
        r.run(&lk, s);
        assert!(!lk.locked && lk.held && lk.leaving);
        assert_eq!((r.state, r.mark), (Some(false), false));
        assert_eq!(r.timers, ["leave"]);
        assert!(r.veiled);
        assert_eq!(r.told.last(), Some(&(true, true)));
        // "leave" (220 ms on): let go
        let s = lk.leave(true);
        r.run(&lk, s);
        assert!(!lk.held && !lk.leaving && !lk.rust_lock);
        assert_eq!(r.told.last(), Some(&(false, false)));
        assert_eq!(r.timers, ["leave", "reveal"]);
    }

    #[test]
    fn another_lockers_unlock_is_ignored() {
        let (mut lk, mut r) = (Lockstate::default(), Rec::default());
        // (the lock begins while tessera-ui doesn't draw it: not the Rust lock)
        let s = lk.set_locked(true, "zoom", false, false);
        r.run(&lk, s);
        assert!(lk.locked && lk.held && !lk.rust_lock);
        assert!(lk.unlocked(&json!({"unlocked": true}), "zoom", false, true).is_empty());
        assert!(lk.locked && r.mark);
    }

    #[test]
    fn no_transition_lets_go_at_once_and_a_refused_lock_isnt_locked() {
        let (mut lk, mut r) = (Lockstate::default(), Rec::default());
        let s = lk.set_locked(true, "none", false, true);
        r.run(&lk, s);
        let s = lk.unlocked(&json!({"unlocked": true}), "none", false, true);
        r.run(&lk, s);
        assert!(!lk.locked && !lk.held && !lk.leaving);
        assert!(r.timers.is_empty());
        assert_eq!(r.fx, ["rest", "rest"]);
        // refused by the compositor: let go, unlocked, the mark gone
        let s = lk.set_locked(true, "none", false, true);
        r.run(&lk, s);
        let s = lk.refused("zoom", false, true);
        r.run(&lk, s);
        assert!(!lk.locked && !lk.held && !r.mark);
        assert_eq!(r.fx.last(), Some(&"reveal"));
    }

    #[test]
    fn a_mark_at_start_locks_again() {
        let (mut lk, mut r) = (Lockstate::default(), Rec::default());
        assert!(lk.restore(false, false, true).is_empty());
        assert!(!lk.locked);
        let s = lk.restore(true, true, true);
        assert!(s.contains(&LockStep::FinishIntro));
        r.run(&lk, s);
        assert!(lk.locked && lk.held && lk.rust_lock && r.mark);
    }

    #[test]
    fn only_the_rust_locks_unlock_counts() {
        assert!(unlocks(&json!({"unlocked": true}), true));
        // another locker drew it: its word isn't taken
        assert!(!unlocks(&json!({"unlocked": true}), false));
        assert!(!unlocks(&json!({"unlocked": false}), true));
        assert!(!unlocks(&json!({"unlocked": "true"}), true));
        assert!(!unlocks(&json!({"secure": true}), true));
    }
}

/// $XDG_RUNTIME_DIR/tessera-locked-<Hyprland instance>: there while this
/// session's screen is locked (gone at reboot, and another Hyprland session
/// has another name, so a new login never starts locked)
fn locked_mark() -> std::path::PathBuf {
    locked_mark_for(std::env::var("XDG_RUNTIME_DIR").ok(), std::env::var("HYPRLAND_INSTANCE_SIGNATURE").ok(), unsafe { libc::getuid() })
}

/// The mark's path (the same as System's lock_mark in host-system, which
/// reads it as it starts, the QML's services/System.qml lockMark and
/// keep-shell.sh): the runtime folder, else /run/user/<uid>, never a /tmp
/// other users share; an unset or empty instance is "none"
pub fn locked_mark_for(run: Option<String>, sig: Option<String>, uid: u32) -> std::path::PathBuf {
    let run = run.filter(|s| !s.is_empty()).unwrap_or_else(|| format!("/run/user/{uid}"));
    locked_mark_in(std::path::Path::new(&run), sig.as_deref())
}

fn locked_mark_in(run: &std::path::Path, sig: Option<&str>) -> std::path::PathBuf {
    let sig = sig.filter(|s| !s.is_empty()).unwrap_or("none");
    run.join(format!("tessera-locked-{sig}"))
}

/// How an unlock goes (Lock.qml's): not held yet (locked and unlocked again
/// before the lock showed) only reveals; "none" lets go at once; otherwise the
/// lock's content lifts away first (zoom or not) and "leave" lets go after
#[derive(Debug, PartialEq)]
enum UnlockStep {
    Reveal,
    Instant,
    Lift { zoom: bool },
}

/// `ipc call lock state`: "locked" once the shell means to be locked, holds
/// the session lock and the compositor said it's locked (the lock part's
/// `secure`); "unlocked" once none of that is left; "locking" or
/// "unlocking" in between (audit #719)
pub fn lock_answer(locked: bool, held: bool, secure: bool) -> &'static str {
    match (locked, held, secure) {
        (true, true, true) => "locked",
        (false, false, false) => "unlocked",
        (true, _, _) => "locking",
        _ => "unlocking",
    }
}

fn unlock_step(held: bool, transition: &str) -> UnlockStep {
    if !held {
        UnlockStep::Reveal
    } else if transition == "none" {
        UnlockStep::Instant
    } else {
        UnlockStep::Lift { zoom: transition == "zoom" }
    }
}

/// The lock part's "unlocked" counts only when the Rust lock holds the
/// session (never one another locker drew)
fn unlocks(e: &Value, rust_lock: bool) -> bool {
    e["unlocked"] == true && rust_lock
}

/// The lock's own state (Lock.qml's locked, held, leaving and rustLock),
/// and what each change asks for, as steps: decided here without a Host,
/// so it can be tested (audit #88); Bridges::run_lock does the steps
#[derive(Default, Debug)]
struct Lockstate {
    locked: bool,
    /// the compositor's session lock is held
    held: bool,
    /// the lock's content is lifting away; "leave" lets go
    leaving: bool,
    /// tessera-ui's lock part drew this lock (decided as the hold begins)
    rust_lock: bool,
}

/// One thing a lock change asks Bridges to do
#[derive(Debug, Clone, PartialEq)]
enum LockStep {
    /// "locked" in the shell state and to System; the mark written or removed
    Locked(bool),
    CancelLeave,
    FinishIntro,
    Zoom(bool),
    Veil,
    Unveil,
    /// a LockFx step and its length
    Fx(&'static str, i64),
    /// the lock part told held, leaving and the rest
    TellLock,
    Later(&'static str, u64),
}

impl Lockstate {
    /// Lock or unlock (`transition`: lock.unlockTransition; `intro`: the
    /// login intro shows; `draws_lock`: tessera-ui draws the lock now)
    fn set_locked(&mut self, locked: bool, transition: &str, intro: bool, draws_lock: bool) -> Vec<LockStep> {
        let mut out = Vec::new();
        if self.locked == locked {
            return out;
        }
        self.locked = locked;
        out.push(LockStep::Locked(locked));
        out.push(LockStep::CancelLeave);
        if intro {
            out.push(LockStep::FinishIntro);
        }
        if locked {
            let was_leaving = std::mem::replace(&mut self.leaving, false);
            if self.held {
                // (locked again inside the 220 ms lift: the lock part hears it
                // isn't leaving any more, or it ignored every password from
                // then on; the veil and the effect go back to locked; audit #201)
                if was_leaving {
                    out.push(LockStep::TellLock);
                    out.push(LockStep::Unveil);
                    out.push(LockStep::Zoom(true));
                    out.push(LockStep::Fx("rest", 0));
                }
                return out;
            }
            // Acquire the compositor lock immediately. Animation must never
            // leave an unlocked, input-transparent password-entry interval.
            out.extend(self.hold(true, draws_lock));
            out.push(LockStep::Zoom(true));
            out.push(LockStep::Fx("rest", 0));
        } else {
            match unlock_step(self.held, transition) {
                UnlockStep::Reveal => {
                    // locked and unlocked again before the lock showed
                    out.push(LockStep::Unveil);
                    out.push(LockStep::Fx("reveal", 300));
                }
                UnlockStep::Instant => {
                    out.push(LockStep::Unveil);
                    out.push(LockStep::Fx("rest", 0));
                    out.extend(self.hold(false, draws_lock));
                }
                UnlockStep::Lift { zoom } => {
                    // Lock → desktop: while the lock's content lifts away, the desktop
                    // is set back behind it and the veil goes up, so the first frame
                    // without the lock looks just like the last one; the
                    // compositor lock is let go only by "leave", 220 ms on
                    out.push(LockStep::Zoom(zoom));
                    out.push(LockStep::Veil);
                    out.push(LockStep::Fx("prepare", 0));
                    self.leaving = true;
                    out.push(LockStep::TellLock);
                    out.push(LockStep::Later("leave", 220));
                }
            }
        }
        out
    }

    /// Hold the session lock or let it go
    fn hold(&mut self, held: bool, draws_lock: bool) -> Vec<LockStep> {
        if self.held == held {
            return Vec::new();
        }
        self.held = held;
        // (whoever draws the lock as it begins keeps it)
        self.rust_lock = held && draws_lock;
        vec![LockStep::TellLock]
    }

    /// The lock part's word: its "unlocked" unlocks, for its own lock only
    fn unlocked(&mut self, e: &Value, transition: &str, intro: bool, draws_lock: bool) -> Vec<LockStep> {
        if unlocks(e, self.rust_lock) {
            self.set_locked(false, transition, intro, draws_lock)
        } else {
            Vec::new()
        }
    }

    /// The compositor refused tessera-ui's lock: let go, and not locked
    fn refused(&mut self, transition: &str, intro: bool, draws_lock: bool) -> Vec<LockStep> {
        let mut out = self.hold(false, draws_lock);
        out.extend(self.set_locked(false, transition, intro, draws_lock));
        out
    }

    /// At start: the mark of a shell that ended while locked locks again
    fn restore(&mut self, marked: bool, intro: bool, draws_lock: bool) -> Vec<LockStep> {
        if marked {
            self.set_locked(true, "zoom", intro, draws_lock)
        } else {
            Vec::new()
        }
    }

    /// "leave", 220 ms after the lift began: let go
    fn leave(&mut self, draws_lock: bool) -> Vec<LockStep> {
        let mut out = vec![LockStep::Later("reveal", 150)]; // (in case the lock doesn't report letting go)
        self.leaving = false;
        out.extend(self.hold(false, draws_lock));
        out
    }
}
