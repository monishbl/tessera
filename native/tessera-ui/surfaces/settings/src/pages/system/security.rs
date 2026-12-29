//! Privacy & Security (pages/security.qml) with Fingerprint and Face
//! (biometrics.qml, its untitled part) and the add-a-finger sheet
//! (FingerprintSheet.qml, FingerprintArt.qml: art.rs).
//!
//! What only the shell knows comes in feed.system (RustBridgeSystem.qml):
//! `fingerprint`, `sheet`, `face`, `check` (sharing-check.py's status),
//! `quickShare`, `ports`, `updatesRunning`. Everything that changes the
//! system (enrolling, removing a finger, PAM, Howdy, the firewall, Quick
//! Share's trust) is the shell's: cx.ask("system", …).
//!
//! Not as the QML: the sheet isn't its own window over the whole screen; it
//! takes the page's place (on a dimmed backdrop) while it's open, and Esc
//! closes Settings rather than the sheet (Cancel closes the sheet).

use super::super::super::model::{btn, Ctx, MenuItem, Opt, Page, Row};
use super::art;
use serde_json::{json, Value};

fn s(v: &Value) -> String {
    v.as_str().unwrap_or("").to_string()
}

fn strings(v: &Value) -> Vec<String> {
    v.as_array().map(|a| a.iter().filter_map(|x| x.as_str().map(str::to_string)).collect()).unwrap_or_default()
}

/// "Keep clipboard history" (`clipboard.keepHours`; 0: until it's cleared)
const CLIP_HOURS: [i64; 5] = [0, 1, 24, 168, 720];

/// Which choice is on; -1: hours of their own, from the file
fn clip_index(hours: i64) -> i32 {
    CLIP_HOURS.iter().position(|h| *h == hours).map_or(-1, |i| i as i32)
}

/// The fingers in fprintd's order, with their names (Fingerprint.fingerNames)
pub fn fingers(feed: &Value) -> Vec<(String, String)> {
    feed["fingerprint"]["fingerOrder"]
        .as_array()
        .map(|a| a.iter().filter_map(|k| k.as_str()).map(|k| (k.to_string(), s(&feed["fingerprint"]["fingerNames"][k]))).collect())
        .unwrap_or_default()
}

pub fn finger_name(feed: &Value, f: &str) -> String {
    let n = s(&feed["fingerprint"]["fingerNames"][f]);
    if n.is_empty() {
        f.to_string()
    } else {
        n
    }
}

/// The page's firewall line (security.qml's Firewall row)
pub fn firewall_detail(error: &str, kind: &str, open: usize, why: &str, asked: bool) -> String {
    if !error.is_empty() {
        error.to_string()
    } else if kind.is_empty() {
        "No firewall stands in sharing's way.".into()
    } else if open > 0 {
        format!("Your firewall ({kind}) lets Quick Share and LocalSend through now, while you're {}, and closes again after.", if why.is_empty() { "sharing" } else { why })
    } else {
        format!("Your firewall ({kind}) lets Quick Share and LocalSend through only while you're visible to others or sharing.{}", if asked { " Closed now." } else { "" })
    }
}

/// What's said under the sheet's print, and its title (FingerprintSheet.qml)
pub fn sheet_texts(done: bool, failed: bool, edges: bool, finger: &str, retry: &str, stage: &str, error: &str, target: i32) -> (String, String) {
    const STEPS: [&str; 11] = [
        "Rest the middle of your finger flat on the reader, then lift it.",
        "Again, a little higher up your finger.",
        "Again, with your finger a little to the right.",
        "Again, a little lower, toward the crease.",
        "Again, with your finger a little to the left.",
        "Touch with the tip of your finger.",
        "Roll onto the upper right edge.",
        "Now the lower right edge.",
        "Now the bottom of the print, near the crease.",
        "Now the lower left edge.",
        "And last, the upper left edge.",
    ];
    let title = if done {
        format!("Your {finger} is added")
    } else if stage == "saving" {
        "Saving your fingerprint".into()
    } else if failed {
        "That didn't work".into()
    } else if edges {
        "Now the edges".into()
    } else {
        format!("Add your {finger}")
    };
    let text = if done {
        "It unlocks the lock screen now, and password prompts where you've turned that on.".to_string()
    } else if failed {
        error.to_string()
    } else if !retry.is_empty() {
        retry.to_string()
    } else if stage == "starting" {
        "Getting the reader ready…".into()
    } else if stage == "saving" {
        "Lift your finger. The reader stores it securely, which can take up to a minute.".into()
    } else {
        STEPS.get(target.max(0) as usize).copied().unwrap_or("").to_string()
    };
    (title, text)
}

/// How long the sheet takes to go (Theme.motion.panel 300 ms × 0.66)
const SHEET_CLOSE_MS: u64 = 200;

/// The add-a-finger sheet, in the page's place while it's open
fn sheet(cx: &mut Ctx, p: &mut Page, finger: &str) {
    let feed = cx.feed;
    let fp = &feed["system"]["fingerprint"];
    let sh = &feed["system"]["sheet"];
    let stage = s(&fp["enrollStage"]);
    let done = stage == "done";
    let failed = stage == "error";
    let taken = art::taken(done, fp["enrollCount"].as_i64().unwrap_or(0), fp["enrollStages"].as_i64().unwrap_or(0));
    let target: i32 = if done || failed { -1 } else { taken as i32 };
    let edges = target >= 5;
    let name = finger_name(&feed["system"], finger).to_lowercase();
    let name = if name.is_empty() { "finger".to_string() } else { name };
    let retry = s(&sh["retry"]);
    let (title, text) = sheet_texts(done, failed, edges, &name, &retry, &stage, &s(&fp["enrollError"]), target);
    let saving = stage == "saving";
    let caption = if done || saving {
        "All 11 sections recorded".to_string()
    } else if failed {
        String::new()
    } else {
        format!("Section {} of 11 · {}", target + 1, if edges { "the edges" } else { "the centre" })
    };
    let flash = sh["flash"].as_bool().unwrap_or(false);
    let mut data: Vec<Opt> = art::section_paths()
        .iter()
        .enumerate()
        .map(|(i, path)| Opt::new(path.clone()).on(i < taken).off(i as i32 == target).style(if flash && i as i32 == target { 1 } else { 0 }).num(i as f32))
        .collect();
    // (the misses and takes so far: the print shakes and bumps with each)
    data.push(Opt::new("").id("meta").num(sh["misses"].as_f64().unwrap_or(0.0) as f32).style(sh["takes"].as_i64().unwrap_or(0) as i32).on(cx.local_b("fp.closing")));

    // Buttons: Add Another Finger (done, another free), Try Again (failed), Done / Cancel
    let enrolled = strings(&fp["enrolled"]);
    let all = fingers(&feed["system"]);
    let next = all.iter().map(|f| f.0.clone()).find(|f| !enrolled.contains(f) && f != finger);
    let mut rows = Vec::new();
    if done {
        if let Some(n) = next {
            let id = cx.on(move |cx, _| {
                cx.local.remove("fp.autoclose");
                cx.local_set("fp.sheet", n.clone());
                cx.ask("system", "fpEnroll", json!([n.clone()]));
            });
            rows.push(Row::new("").button("Add another finger", id));
        }
    }
    if failed {
        let f = finger.to_string();
        let id = cx.on(move |cx, _| cx.ask("system", "fpEnroll", json!([f.clone()])));
        rows.push(Row::new("").button("Try again", id));
    }
    let enrolling = fp["enrolling"].as_bool().unwrap_or(false);
    let close = cx.on(move |cx, _| {
        if enrolling {
            cx.ask("system", "fpCancel", Value::Null);
        }
        // (it fades and shrinks away first: FingerprintSheet.qml 70–82,
        // close 0.66 × the panel's 300 ms; then the page comes back)
        if !cx.local_b("fp.closing") {
            cx.local_set("fp.closing", true);
            cx.local.remove("fp.closed");
            cx.spawn("fp.closed", || {
                std::thread::sleep(std::time::Duration::from_millis(SHEET_CLOSE_MS));
                Value::Bool(true)
            });
        }
    });
    if saving {
        // (no Cancel: stopping the reader mid-save loses the print)
        rows.push(Row::new("Saving…").spinner());
    } else {
        let b = Row::new("").button(if done { "Done" } else { "Cancel" }, close);
        rows.push(if done { b.primary() } else { b });
    }
    // Done: the check shows, then the sheet closes by itself (unless another
    // finger is being added from it)
    if done && !cx.local_b("fp.closing") {
        if cx.local_b("fp.autoclose") {
            cx.local.remove("fp.autoclose");
            cx.local_set("fp.closing", true);
            cx.local.remove("fp.closed");
            cx.spawn("fp.closed", || {
                std::thread::sleep(std::time::Duration::from_millis(SHEET_CLOSE_MS));
                Value::Bool(true)
            });
        } else if !cx.local_b("fp.autoclose.asked") {
            cx.local_set("fp.autoclose.asked", true);
            cx.spawn("fp.autoclose", || {
                std::thread::sleep(std::time::Duration::from_millis(1800));
                Value::Bool(true)
            });
        }
    }
    if !done {
        // (one that ran out for the finger before: it closed the next one's
        // sheet the moment it was done)
        cx.local.remove("fp.autoclose");
        cx.local.remove("fp.autoclose.asked");
    }

    let blk = p.custom("system", "fp-sheet");
    blk.title(title).text(text).data(data);
    blk.footer = caption;
    blk.on = done;
    blk.dim = !retry.is_empty() && !done && !failed;
    blk.num = target as f32;
    for r in rows {
        blk.row(r);
    }
}

/// The Face group's footer: where it works, and the privacy line
pub fn face_footer(rgb: bool, installed: bool) -> String {
    let what = if !installed {
        if rgb {
            "Look at the screen and blink to unlock it. A regular camera can be fooled by a video of you, so it's less secure than a password, a fingerprint or an infrared camera."
        } else {
            "Look at the screen to unlock it. It's less secure than a password or a fingerprint: someone who looks very like you might get in."
        }
    } else if rgb {
        "Face unlock is for the lock screen; the first login after a restart always needs your password. A regular camera can be fooled by a video of you blinking, so after the computer sleeps, or once it has been locked 30 minutes, the lock screen asks for your password. Each change asks for your password."
    } else {
        "Face unlock is for the lock screen; the first login after a restart always needs your password. Each change asks for your password."
    };
    format!("{what} Your face is stored on this computer only and never leaves it.")
}

/// The administrator switch: an infrared camera only (a regular camera
/// never approves one; a fingerprint or the password still do)
pub const ADMIN_LABEL: &str = "Also approve administrator prompts with your face (infrared camera)";

pub fn admin_detail(allowed: bool, changing: bool) -> &'static str {
    if !allowed {
        "Needs an infrared camera"
    } else if changing {
        "Changing…"
    } else {
        "Prompts look for your face first, then your fingerprint or password as before. Changing this asks for your password."
    }
}

/// A camera's kind, said plainly
pub fn camera_detail(rgb: bool, both: bool) -> &'static str {
    match (rgb, both) {
        (false, false) => "Infrared camera: a photo can't fool it",
        (true, false) => "Regular camera: you blink to unlock. A video of you blinking can fool it",
        (false, true) => "Infrared is used: a photo can't fool it. Recommended",
        (true, true) => "Regular is used: a video of you blinking can fool it. Infrared is safer",
    }
}

/// The Face group's camera row: its name and kind, and a choice when this
/// computer has both kinds
fn camera_row(cx: &mut Ctx, face: &Value, camera: &str, rgb: bool, busy: &str) -> Row {
    let cams = face["cameras"].as_array().cloned().unwrap_or_default();
    let has = |k: &str| cams.iter().any(|c| c["kind"] == k);
    let both = has("ir") && has("rgb");
    let row = Row::new(if camera.is_empty() { "Camera".to_string() } else { camera.to_string() }).icon("camera").detail(camera_detail(rgb, both));
    if !both {
        return row;
    }
    // (the first of each kind: infrared, regular)
    let pick: Vec<String> = ["ir", "rgb"].iter().filter_map(|k| cams.iter().find(|c| c["kind"] == *k)).map(|c| s(&c["path"])).collect();
    let id = cx.on(move |cx, a| {
        if let Some(p) = pick.get(a.i.max(0) as usize) {
            cx.ask("system", "faceCamera", json!(p));
        }
    });
    row.segmented(&["Infrared", "Regular"], if rgb { 1 } else { 0 }, id).width(200.0).enabled(busy.is_empty())
}

/// The fingerprint group's footer: every prompt takes a finger or the
/// password, the login screen the password (audit #795: no "password once
/// per boot" mode any more)
/// Why fprintd, installed, can't use a reader it should (fingerprint.py's
/// `problem`). It only said "Restart, then open this page again", which
/// never helped a reader fprintd doesn't see
fn finger_problem(problem: &str, id: &str) -> String {
    match problem {
        "noDevice" => format!(
            "Found, but the fingerprint service (fprintd) doesn't see it. If you've just installed its driver, restart once. If this stays, this model{} needs a driver Linux doesn't have yet, or it's switched off in the computer's firmware settings. Your password works as always.",
            if id.is_empty() { String::new() } else { format!(" ({id})") }
        ),
        "notAllowed" => "Found, but you're not allowed to use it from here. Sign in at this computer, not remotely, then try again.".into(),
        _ => "Found, but the fingerprint service (fprintd) didn't answer. Try again starts it; it may ask for your password.".into(),
    }
}

fn finger_footer(pam_error: &str) -> String {
    format!(
        "Password prompts and sudo wait a few seconds for a finger, then ask for your password, every time. The login screen always asks for your password: it unlocks your saved passwords. Changing these asks for your password.{}",
        if pam_error.is_empty() { String::new() } else { format!(" {pam_error}") }
    )
}

/// Where a finger can work: (setPam key, label, detail). The login screen
/// only while an older Tessera's finger is still in its PAM file (the next
/// update takes it out; switching it off here does it now)
fn finger_places(login_left: bool) -> Vec<(&'static str, &'static str, String)> {
    let mut places = vec![
        ("polkit", "Password prompts", "When an app or Tessera asks for an administrator's password: a finger or your password".to_string()),
        ("sudo", "sudo in terminals", "sudo asks for a finger first, then your password".to_string()),
    ];
    if login_left {
        places.push(("login", "Login screen", "Now always asks for your password. Switch this off to take out the finger an older Tessera added".to_string()));
    }
    places
}

/// Fingerprint and Face (biometrics.qml)
pub fn biometrics(cx: &mut Ctx, p: &mut Page) {
    let feed = cx.feed;
    let sys = &feed["system"];
    let fp = &sys["fingerprint"];
    let confirming = cx.local_s("bio.confirming");
    let updates_running = sys["updatesRunning"].as_bool().unwrap_or(false);

    // ── Fingerprint: only on a computer with a reader ──
    if fp["hasReader"].as_bool().unwrap_or(false) {
        let ready = fp["ready"].as_bool().unwrap_or(false);
        let pam_error = s(&fp["pamError"]);
        let footer = if !ready { String::new() } else { finger_footer(&pam_error) };
        let mut rows: Vec<Row> = Vec::new();

        // 1. What the reader still needs
        if !ready {
            let missing = strings(&fp["missing"]);
            let install_error = s(&fp["installError"]);
            let fix_error = s(&fp["fixError"]);
            let fixing = fp["fixing"].as_bool().unwrap_or(false);
            let slow = fp["slowStart"].as_bool().unwrap_or(false);
            let detail = if !install_error.is_empty() {
                install_error.clone()
            } else if fp["readerUnsupported"].as_bool().unwrap_or(false) {
                "Found, but it has no Linux driver yet (libfprint). Your password works as always; fprint.freedesktop.org lists the readers that do.".into()
            } else if !missing.is_empty() {
                format!(
                    "Found. To use it, install {}{}. It asks for your password once.",
                    missing.join(", "),
                    if fp["aur"].as_bool().unwrap_or(false) { " (from the AUR: Tessera sets up an AUR helper first if there's none)" } else { "" }
                )
            } else if fixing {
                "Setting up the reader. Its firmware is updating; this takes about a minute.".into()
            } else if !fix_error.is_empty() {
                fix_error.clone()
            } else if slow {
                "Found. Its driver updates the reader's firmware the first time, which takes about a minute, and the system stops it after 15 seconds. Set up gives it the time it needs.".into()
            } else {
                finger_problem(&s(&fp["problem"]), &s(&fp["readerId"]))
            };
            let name = s(&fp["readerName"]);
            let mut r = Row::new(if name.is_empty() { "Fingerprint reader".to_string() } else { name }).detail(detail).tone(if !install_error.is_empty() || !fix_error.is_empty() { 2 } else { 0 });
            // (what helps: starting the service, or only looking again. A
            // driver that isn't there, or a remote sign-in: no button)
            let problem = if slow || fp["readerUnsupported"].as_bool().unwrap_or(false) { String::new() } else { s(&fp["problem"]) };
            if problem == "noDevice" && missing.is_empty() {
                let id = cx.on(|cx, _| cx.ask("system", "fpRefresh", Value::Null));
                r = r.buttons(vec![btn("Check again").icon("arrow-clockwise")], id);
            } else if (slow || problem == "noAnswer") && missing.is_empty() {
                let id = cx.on(|cx, _| cx.ask("system", "fpFix", Value::Null));
                r = r.buttons(vec![btn(if fixing { "Setting up…" } else if !slow { "Try again" } else { "Set up reader" }).icon("fingerprint").primary().on(fixing)], id);
            } else if !missing.is_empty() {
                let installing = fp["installing"].as_bool().unwrap_or(false);
                let id = cx.on(|cx, _| cx.ask("system", "fpInstall", Value::Null));
                r = r.buttons(vec![btn(if installing { "Installing…" } else { "Install" }).icon("download-simple").primary().on(installing).off(updates_running)], id);
            }
            rows.push(r);
        }

        // 2. The fingers
        let enrolled = strings(&fp["enrolled"]);
        if ready {
            for f in &enrolled {
                let asking = confirming == *f;
                let name = finger_name(sys, f);
                let fc = f.clone();
                let id = cx.on(move |cx, a| {
                    // (asking: [Keep, Remove …]; else [Remove])
                    if asking && a.i == 0 {
                        cx.local_set("bio.confirming", "");
                    } else if !asking {
                        cx.local_set("bio.confirming", fc.clone());
                    } else {
                        cx.local_set("bio.confirming", "");
                        cx.ask("system", "fpRemove", json!([fc.clone()]));
                    }
                });
                let mut b = Vec::new();
                if asking {
                    b.push(btn("Keep"));
                }
                b.push(btn(if asking { format!("Remove {name}") } else { "Remove".into() }).danger());
                rows.push(Row::new(name).icon("fingerprint").detail(if asking { "It's deleted from the reader: you'd add it again to use it." } else { "" }).buttons(b, id));
            }
            // Adding one: the free fingers, the one picked
            let free: Vec<(String, String)> = fingers(sys).into_iter().filter(|f| !enrolled.contains(&f.0)).collect();
            let pick = cx.local_s("bio.pick");
            let chosen = if free.iter().any(|f| f.0 == pick) { pick } else { free.first().map(|f| f.0.clone()).unwrap_or_default() };
            let busy = fp["enrolling"].as_bool().unwrap_or(false) || s(&fp["enrollStage"]) == "waiting";
            let keys: Vec<String> = free.iter().map(|f| f.0.clone()).collect();
            let names: Vec<String> = free.iter().map(|f| f.1.clone()).collect();
            let index = keys.iter().position(|k| *k == chosen).map_or(-1, |i| i as i32);
            let pick_id = cx.on(move |cx, a| {
                if let Some(k) = keys.get(a.i.max(0) as usize) {
                    cx.local_set("bio.pick", k.clone());
                }
            });
            let ch = chosen.clone();
            let add = cx.on(move |cx, _| {
                cx.local_set("fp.closing", false);
                cx.local.remove("fp.autoclose");
                cx.local_set("fp.sheet", ch.clone());
                cx.ask("system", "fpEnroll", json!([ch.clone()]));
            });
            // (a Dropdown and Add side by side: the window's menu opens for
            // the dropdown, its items given here as a Choice's would be)
            let items = names.iter().enumerate().map(|(i, n)| MenuItem::new(n.clone()).checked(i as i32 == index)).collect();
            cx.menu(&pick_id, items);
            let mut r = Row::new(if enrolled.is_empty() { "Add a fingerprint" } else { "Add another" })
                .detail("The reader is read 11 times, a different part of your finger each time")
                .choice(&names, index, pick_id.clone())
                .width(190.0);
            r.control = "custom";
            r.group = "system".into();
            r.sub = "pick-add".into();
            rows.push(r.data(vec![Opt::new("Add").icon("fingerprint").off(busy || chosen.is_empty()).id(add)]));

            // 3. Where a finger works
            let lock = cx.b("lock.fingerprint");
            let t = cx.toggle("lock.fingerprint");
            rows.push(Row::new("Unlock the lock screen").detail("Touch the reader or type your password").switch(lock, t));
            let pam_busy = s(&fp["pamBusy"]);
            for (key, label, detail) in finger_places(fp["pam"]["login"].as_bool().unwrap_or(false)) {
                let on = fp["pam"][key].as_bool().unwrap_or(false);
                let id = cx.on(move |cx, _| cx.ask("system", "fpSetPam", json!([key, !on])));
                rows.push(Row::new(label).detail(if pam_busy == key { "Changing…".to_string() } else { detail }).switch(on, id).enabled(pam_busy.is_empty()));
            }
        }
        let g = p.group("Fingerprint");
        g.footer(footer);
        for r in rows {
            g.row(r);
        }
    }

    // ── Face: any real camera (infrared, or regular with a blink); the lock
    // screen, and administrator prompts only when switched on ──
    let face = &sys["face"];
    if face["hasCamera"].as_bool().unwrap_or(false) {
        let installed = face["installed"].as_bool().unwrap_or(false);
        let set_up = face["setUp"].as_bool().unwrap_or(false);
        let faces = face["faces"].as_i64().unwrap_or(0);
        let busy = s(&face["busy"]);
        let error = s(&face["error"]);
        let camera = s(&face["camera"]);
        let rgb = s(&face["kind"]) == "rgb";
        let (step, steps) = (face["step"].as_i64().unwrap_or(0), face["steps"].as_i64().unwrap_or(3));
        let footer = if !error.is_empty() {
            error
        } else {
            face_footer(rgb, installed)
        };
        let mut rows = Vec::new();

        // 1. The camera: which kind, and a choice when there are both
        rows.push(camera_row(cx, face, &camera, rgb, &busy));

        // 2. Setting up, a step at a time
        if !installed {
            let ie = s(&face["installError"]);
            let installing = face["installing"].as_bool().unwrap_or(false);
            let id = cx.on(|cx, _| cx.ask("system", "faceInstall", Value::Null));
            let needs = if rgb && face["cv2"].as_bool() != Some(true) {
                "Needs Howdy (howdy-next, from the AUR: Tessera sets up an AUR helper first if there's none) and OpenCV for Python, for the blink. It asks for your password once."
            } else {
                "Needs Howdy (howdy-next, from the AUR: Tessera sets up an AUR helper first if there's none). It asks for your password once."
            };
            rows.push(
                Row::new("Install face unlock")
                    .detail(if ie.is_empty() { format!("Step {} of {steps}. {needs}", step + 1) } else { ie.clone() })
                    .tone(if ie.is_empty() { 0 } else { 2 })
                    .buttons(vec![btn(if installing { "Installing…" } else { "Install" }).icon("download-simple").primary().on(installing).off(updates_running)], id),
            );
        }
        if installed && !set_up {
            let id = cx.on(|cx, _| cx.ask("system", "faceSetUp", Value::Null));
            let progress = face["progress"].as_i64().unwrap_or(-1);
            let detail = if busy == "models" {
                format!("Downloading the eye model… {}%", progress.max(0))
            } else if rgb {
                format!("Step {} of {steps}. Downloads Howdy's face models and an eye model for the blink (54 MB), once", step + 1)
            } else {
                format!("Step {} of {steps}. Downloads Howdy's face models, once", step + 1)
            };
            let working = busy == "setup" || busy == "models";
            rows.push(
                Row::new("Set up the camera")
                    .detail(detail)
                    .buttons(vec![btn(if working { "Setting up…" } else { "Set up" }).primary().on(working).off(!busy.is_empty() && !working)], id),
            );
        }
        if set_up {
            let asking = confirming == "faces";
            let adding = busy == "add" || busy == "enrol";
            let label = if adding {
                "Look at the camera…".to_string()
            } else if faces == 0 {
                "Add your face".into()
            } else if faces == 1 {
                "1 face added".into()
            } else {
                format!("{faces} faces added")
            };
            let detail = if adding && rgb {
                "Look at the camera and blink a few times, in normal light".to_string()
            } else if adding {
                "Hold still for a moment, in normal light".to_string()
            } else if faces == 0 {
                format!("Step {steps} of {steps}. Look at the camera for a few seconds")
            } else {
                "Add another (with glasses, say) for better recognition".to_string()
            };
            // [Keep]? [Remove …]? [Add …]
            let mut b = Vec::new();
            let mut acts: Vec<&'static str> = Vec::new();
            if asking {
                b.push(btn("Keep"));
                acts.push("keep");
            }
            if faces > 0 {
                let t = if busy == "clear" {
                    "Removing…".to_string()
                } else if asking {
                    if faces == 1 { "Remove your face".to_string() } else { format!("Remove all {faces} faces") }
                } else {
                    "Remove all".into()
                };
                b.push(btn(t).danger().off(!busy.is_empty()));
                acts.push("remove");
            }
            let add = btn(if faces == 0 { "Add face" } else { "Add another" }).icon("smiley").on(adding).off(!busy.is_empty() && !adding);
            b.push(if faces == 0 { add.primary() } else { add });
            acts.push("add");
            let id = cx.on(move |cx, a| match acts.get(a.i.max(0) as usize).copied() {
                Some("keep") => cx.local_set("bio.confirming", ""),
                Some("remove") => {
                    if !asking {
                        cx.local_set("bio.confirming", "faces");
                    } else {
                        cx.local_set("bio.confirming", "");
                        cx.ask("system", "faceClear", Value::Null);
                    }
                }
                Some("add") => cx.ask("system", "faceAdd", Value::Null),
                _ => {}
            });
            rows.push(Row::new(label).detail(detail).buttons(b, id));
            if faces > 0 {
                // 3. Try it, as the lock would
                let state = s(&face["tryState"]);
                let text = s(&face["tryText"]);
                let running = state == "running";
                let id = cx.on(|cx, _| cx.ask("system", "faceTry", Value::Null));
                let hint = if rgb { "Look at the camera and blink" } else { "Look at the camera" };
                rows.push(
                    Row::new("Try it")
                        .detail(if text.is_empty() { hint.to_string() } else { text })
                        .tone(if state == "no" { 2 } else { 0 })
                        .buttons(vec![btn(if running { "Looking…" } else { "Try it" }).icon("scan").on(running).off(!busy.is_empty())], id),
                );
                // 4. Where it works
                let on = cx.b("lock.face");
                let t = cx.toggle("lock.face");
                rows.push(Row::new("Unlock the lock screen").detail(if rgb { "Look at the screen and blink, or type your password" } else { "Look at the screen or type your password" }).switch(on, t));
                // (infrared only: a regular camera never approves an administrator)
                let allowed = face["adminAllowed"].as_bool().unwrap_or(false);
                let admin = allowed && face["admin"].as_bool().unwrap_or(false);
                let id = cx.on(move |cx, _| cx.ask("system", "faceAdmin", json!(!admin)));
                let changing = busy == "admin" || busy == "adminOff";
                rows.push(
                    Row::new(ADMIN_LABEL)
                        .detail(admin_detail(allowed, changing))
                        .switch(admin, id)
                        .enabled(allowed && busy.is_empty()),
                );
            }
        }
        let g = p.group("Face");
        g.footer(footer);
        for r in rows {
            g.row(r);
        }
    }
}

/// Recently used's rows: (app, "Microphone · Today 14:02"), per resource in
/// the history's order, each's apps the most recent first (`recent`:
/// privacy_log::recent, as feed.system.privacyRecent; times in ms, `now` in s)
pub fn recent_rows(recent: &Value, now: i64, h24: bool) -> Vec<(String, String)> {
    let mut out = vec![];
    for r in recent.as_array().into_iter().flatten() {
        let what = s(&r["what"]);
        for a in r["apps"].as_array().into_iter().flatten() {
            let last = a["last"].as_i64().unwrap_or(0) / 1000;
            let when = if now - last < 60 { "Now".to_string() } else { super::health::when(last, now, h24) };
            out.push((s(&a["app"]), format!("{what} · {when}")));
        }
    }
    out
}

/// Privacy & Security → Recently used: the apps that used the camera,
/// microphone, location or screen in the last 7 days (the shell's history,
/// kept on this computer only), and Clear history (asked twice)
fn recently_used(cx: &mut Ctx, p: &mut Page) {
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0);
    let rows = recent_rows(&cx.feed["system"]["privacyRecent"], now, cx.clock24());
    let asking = cx.local_b("privacy.clearing");
    let g = p.group("Recently used");
    g.footer("Apps that used your camera, microphone, location or screen in the last 7 days. The history stays on this computer.");
    if rows.is_empty() {
        g.row(Row::new("Nothing in the last 7 days").tone(1));
        return;
    }
    for (app, detail) in rows {
        g.row(Row::new(app).detail(detail));
    }
    let b = if asking { vec![btn("Keep"), btn("Clear history").danger()] } else { vec![btn("Clear history…")] };
    let id = cx.on(move |cx, a| {
        if !asking {
            cx.local_set("privacy.clearing", true);
        } else {
            cx.local_set("privacy.clearing", false);
            if a.i == 1 {
                cx.ask("system", "privacyClearHistory", Value::Null);
            }
        }
    });
    g.row(Row::new(if asking { "Clear the history?" } else { "History" }).detail(if asking { "The list starts again from now." } else { "" }).buttons(b, id));
}

/// Privacy & Security (security.qml)
pub fn security(cx: &mut Ctx, p: &mut Page) {
    // The add-a-finger sheet takes the page while it's open
    // (its close animation over: gone)
    if cx.local_b("fp.closing") && cx.local_b("fp.closed") {
        cx.local_set("fp.closing", false);
        cx.local.remove("fp.closed");
        cx.local_set("fp.sheet", "");
    }
    let finger = cx.local_s("fp.sheet");
    if !finger.is_empty() {
        sheet(cx, p, &finger);
        return;
    }
    let feed = cx.feed;
    let sys = &feed["system"];
    // (Tessera's password prompt not registered: Health's row)
    super::super::about::health::problems(cx, p, &["polkit"], "security");

    // Fingerprint and Face (both shown only with a reader or an IR camera)
    p.part(cx, "", biometrics);

    let island = cx.b("island.enabled");
    let ind = cx.s("privacy.screenShareIndicator");
    let values = ["island", "dot", "both"];
    let pick = cx.pick("privacy.screenShareIndicator", &values);
    p.group("Privacy").row(
        Row::new("Screen sharing shows")
            .detail(if !island {
                "The island is off, so a share shows as the purple dot."
            } else if ind == "island" {
                "In the island while an app shares your screen, with a Stop button; no dot meanwhile."
            } else if ind == "dot" {
                "A purple dot with the other privacy dots; click it to see what's shared or stop it."
            } else {
                "In the island and as a purple dot."
            })
            .segmented(&["Island", "Dot", "Both"], values.iter().position(|v| *v == ind).unwrap_or(0) as i32, pick)
            .width(240.0),
    );
    let hours = cx.f("clipboard.keepHours").max(0.0) as i64;
    let pick = cx.pick_values("clipboard.keepHours", CLIP_HOURS.iter().map(|h| Value::from(*h)).collect());
    let mut keep = Row::new("Keep clipboard history")
        .detail("What you copied longer ago leaves the history. Pinned items always stay")
        .choice(&["Until I clear it", "For an hour", "For a day", "For a week", "For a month"].map(String::from), clip_index(hours), pick)
        .width(220.0);
    if clip_index(hours) < 0 {
        keep = keep.placeholder(format!("For {hours} hours"));
    }
    p.group("").row(keep);
    recently_used(cx, p);

    let check = &sys["check"];
    let passwordless = check["passwordless"].as_bool().unwrap_or(false);
    let qs = &sys["quickShare"];
    let trust_error = s(&qs["trustError"]);
    let trusted = qs["trusted"].as_bool().unwrap_or(false);
    let trust_busy = qs["trustBusy"].as_bool().unwrap_or(false);
    let trust = cx.on(move |cx, _| cx.ask("system", "quickShareTrust", json!([!trusted])));
    let hotspot = cx.get("sharing.quickShareHotspot") != Value::Bool(false);

    let ports = &sys["ports"];
    let perr = s(&ports["error"]);
    let fw = &check["firewall"];
    let kind = s(&fw["kind"]);
    let open = fw["open"].as_array().map_or(0, Vec::len);
    let fw_detail = firewall_detail(&perr, &kind, open, &s(&fw["why"]), fw["asked"].as_bool().unwrap_or(false));
    let failed64 = ports["failedWith"].as_i64() == Some(64);
    let pbusy = ports["busy"].as_bool().unwrap_or(false);
    let mut fw_row = Row::new("Firewall").detail(fw_detail).tone(if perr.is_empty() { 0 } else { 2 });
    if !perr.is_empty() {
        let id = cx.on(move |cx, _| {
            if failed64 {
                cx.go("update", "");
            } else {
                cx.ask("system", "portsRetry", Value::Null);
            }
        });
        fw_row = fw_row.buttons(vec![btn(if failed64 { "Open Software Update" } else { "Try again" }).icon(if failed64 { "arrow-circle-up" } else { "shield-check" }).on(pbusy)], id);
    }

    p.group("Without your password")
        .footer("Only for an administrator at this computer, in the session on screen. Everything else Tessera does as an administrator asks for your password.")
        .row(Row::new("Tessera's helper").detail(if passwordless {
            "Installed: the login screen's wallpaper and look, and the fixes below, don't ask for your password"
        } else {
            "Not installed yet: the login screen's wallpaper and the fixes below ask for your password. The next update installs it."
        }))
        .row(
            Row::new("Fast transfers without asking")
                .visible(hotspot)
                .detail(if !trust_error.is_empty() {
                    trust_error.clone()
                } else if trusted {
                    "Quick Share's direct Wi-Fi link is set up without your password. Any app running as you could set one up too; turn this off to be asked again.".into()
                } else {
                    "Off: your password is asked each time Quick Share sets up a direct Wi-Fi link. Changing this asks for it once.".into()
                })
                .tone(if trust_error.is_empty() { 0 } else { 2 })
                .switch(trusted, trust)
                .enabled(!trust_busy),
        )
        .row(fw_row);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_reader_fprintd_does_not_see_is_not_sent_round_in_circles() {
        let t = finger_problem("noDevice", "04f3:0903");
        assert!(t.contains("restart once") && t.contains("(04f3:0903)") && t.contains("password works"));
        assert!(!finger_problem("noAnswer", "").to_lowercase().contains("restart"));
        assert!(finger_problem("notAllowed", "").contains("Sign in at this computer"));
    }


    #[test]
    fn the_clipboard_history_is_kept_unless_you_say() {
        assert_eq!((clip_index(0), clip_index(24), clip_index(5)), (0, 2, -1));
    }

    #[test]
    fn a_finger_works_at_every_prompt_and_never_at_the_login_screen() {
        let f = finger_footer("");
        assert!(f.contains("every time") && f.contains("login screen always asks for your password"), "{f}");
        assert!(!f.contains("once"), "{f}");
        assert!(finger_footer("Cancelled").ends_with(" Cancelled"));
        let keys: Vec<&'static str> = finger_places(false).into_iter().map(|p| p.0).collect();
        assert_eq!(keys, ["polkit", "sudo"]);
        // (an older Tessera's finger still there: only a way to take it out)
        let left = finger_places(true);
        assert_eq!(left.last().map(|p| p.0), Some("login"));
        assert!(left.last().unwrap().2.contains("always asks for your password"));
        assert!(left.iter().all(|p| !p.2.contains("once after a restart")));
    }

    #[test]
    fn the_firewall_says_where_it_stands() {
        assert_eq!(firewall_detail("", "", 0, "", false), "No firewall stands in sharing's way.");
        assert!(firewall_detail("", "ufw", 2, "", false).contains("while you're sharing,"));
        assert!(firewall_detail("", "ufw", 0, "", true).ends_with("Closed now."));
        assert_eq!(firewall_detail("Broken", "ufw", 0, "", true), "Broken");
    }

    #[test]
    fn the_sheet_names_the_next_touch() {
        let (t, x) = sheet_texts(false, false, false, "right index", "", "", "", 0);
        assert_eq!(t, "Add your right index");
        assert!(x.starts_with("Rest the middle"));
        let (t, _) = sheet_texts(false, false, true, "thumb", "", "", "", 6);
        assert_eq!(t, "Now the edges");
        let (_, x) = sheet_texts(false, false, false, "thumb", "Lift it", "", "", 2);
        assert_eq!(x, "Lift it");
        let (t, _) = sheet_texts(true, false, false, "thumb", "", "done", "", -1);
        assert_eq!(t, "Your thumb is added");
    }

    #[test]
    fn face_says_its_camera_and_where_faces_stay() {
        assert!(camera_detail(false, false).starts_with("Infrared"));
        assert!(camera_detail(true, false).contains("blink"));
        assert!(camera_detail(true, true).contains("Infrared is safer"));
        for (rgb, installed) in [(false, false), (true, false), (true, true)] {
            assert!(face_footer(rgb, installed).ends_with("Your face is stored on this computer only and never leaves it."));
        }
        assert!(face_footer(true, false).contains("video of you"));
        assert!(face_footer(false, true).contains("first login after a restart"));
        // (#785: a regular camera says plainly what can fool it, and what the lock does about it)
        assert!(camera_detail(true, false).contains("video of you blinking"));
        assert!(face_footer(true, true).contains("video of you blinking") && face_footer(true, true).contains("30 minutes"));
        assert!(!face_footer(false, true).contains("video"));
    }

    #[test]
    fn the_admin_switch_needs_infrared() {
        assert!(ADMIN_LABEL.ends_with("(infrared camera)"));
        assert_eq!(admin_detail(false, false), "Needs an infrared camera");
        assert_eq!(admin_detail(false, true), "Needs an infrared camera");
        assert!(admin_detail(true, false).contains("fingerprint or password"));
    }

    #[test]
    fn recently_used_lists_each_app_with_when() {
        let now = 1_800_000_000; // (s)
        let recent = json!([
            {"res": "camera", "what": "Camera", "apps": [{"app": "Zoom", "last": (now - 10) * 1000, "times": 1}]},
            {"res": "mic", "what": "Microphone", "apps": [{"app": "Discord", "last": (now - 7200) * 1000, "times": 3}, {"app": "Zoom", "last": (now - 3 * 86400) * 1000, "times": 1}]},
        ]);
        let rows = recent_rows(&recent, now, true);
        assert_eq!(rows.len(), 3);
        assert_eq!(rows[0], ("Zoom".to_string(), "Camera · Now".to_string()));
        assert_eq!(rows[1].0, "Discord");
        assert!(rows[1].1.starts_with("Microphone · "));
        assert!(rows[2].1.starts_with("Microphone · ") && !rows[2].1.contains("Today"));
        assert!(recent_rows(&Value::Null, now, true).is_empty());
    }

    #[test]
    fn fingers_keep_their_order() {
        let f = serde_json::json!({"fingerprint": {"fingerOrder": ["a", "b"], "fingerNames": {"a": "Thumb", "b": "Index"}}});
        assert_eq!(fingers(&f), vec![("a".to_string(), "Thumb".to_string()), ("b".to_string(), "Index".to_string())]);
        assert_eq!(finger_name(&f, "b"), "Index");
        assert_eq!(finger_name(&f, "z"), "z");
    }
}
