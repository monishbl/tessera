//! Mouse & Trackpad (pages/mouse.qml, with trackpad.qml as its part).
//! The shell's Mouse service applies the settings per device; its list of
//! mice and trackpads comes from RustBridgeInput.qml (`mice`, `touchpads`,
//! `boundaryAvailable`); three-finger drag is a gesture (Keymap: `keymap`).

use super::super::super::model::{Ctx, Page, Row};
use super::{feed, idx};
use serde_json::{json, Value};

pub fn mouse(cx: &mut Ctx, p: &mut Page) {
    let mice: Vec<String> = feed(cx)["mice"].as_array().map(|a| a.iter().filter_map(|x| x.as_str().map(str::to_string)).collect()).unwrap_or_default();

    let speed = cx.f("mouse.speed");
    let sp = cx.num("mouse.speed", 0.05);
    // (one choice: off, or how it shows; "both" from before shows as Ring)
    let now = if !cx.b("findPointer.enabled") || cx.s("findPointer.style") == "off" {
        "off"
    } else if cx.s("findPointer.style") == "grow" {
        "grow"
    } else {
        "ring"
    };
    let values = ["off", "grow", "ring"];
    let fp = cx.on(move |cx, a| {
        let v = values[a.i.clamp(0, 2) as usize];
        cx.set("findPointer.enabled", v != "off");
        if v != "off" {
            cx.set("findPointer.style", v);
        }
    });
    p.group("")
        .footer(match mice.len() {
            0 => "No mouse is connected. These settings apply when one is.".to_string(),
            1 => format!("Applies to {}.", mice[0]),
            n => format!("Applies to {n} mice. Trackpads have their own settings."),
        })
        .row(Row::new("Tracking speed").slider(speed, -1.0, 1.0, 0.0, sp).words("Slow", "Fast").width(240.0))
        .row(Row::new("Shake to find the pointer")
            .detail("Move the mouse quickly back and forth: the pointer grows for a moment, or a ring closes in on it. Works with a trackpad too.")
            .segmented(&["Off", "Bigger", "Ring"], idx(&values, now), fp)
            .width(280.0));

    let natural = cx.b("mouse.naturalScroll");
    let nt = cx.toggle("mouse.naturalScroll");
    let scroll = cx.f("mouse.scrollSpeed");
    let ss = cx.num("mouse.scrollSpeed", 0.1);
    p.group("Scrolling")
        .row(Row::new("Natural scrolling").detail("Content moves the way the wheel turns").switch(natural, nt))
        .row(Row::new("Scroll speed").slider(scroll, 0.2, 3.0, 0.0, ss).words("Slow", "Fast").width(240.0));

    let left = cx.b("mouse.leftHanded");
    let lh = cx.on(|cx, a| cx.set("mouse.leftHanded", a.i == 1));
    p.group("Buttons").row(Row::new("Primary button").detail("Which button clicks; the other opens menus").segmented(&["Left", "Right"], left as i32, lh).width(160.0));

    let focus = cx.s("mouse.focus");
    let fv = ["hover", "click"];
    let fc = cx.pick("mouse.focus", &fv);
    p.group("Windows").footer("Also counts for trackpads.").row(Row::new("Focus")
        .detail(if focus == "click" { "A window takes the keyboard when you click it, as on a Mac" } else { "Workspace changes focus under the pointer. New windows take focus and bring the pointer if needed." })
        .segmented(&["Follows pointer", "On click"], idx(&fv, &focus), fc)
        .width(260.0));

    // (with Undo: the old values are kept in it; audit #114)
    let restore = cx.on(|cx, _| {
        let keys = ["mouse.speed", "mouse.accelProfile", "mouse.naturalScroll", "mouse.scrollSpeed", "mouse.leftHanded", "mouse.middleEmulation", "mouse.focus", "mouse.boundaryMode", "mouse.cornerSize"];
        let old: Vec<(&str, serde_json::Value)> = keys.iter().map(|k| (*k, cx.get(k))).collect();
        cx.toast("Mouse settings are back to their defaults", Some(super::super::about::action(move |cx, _| {
            for (k, v) in &old {
                cx.set(k, v.clone());
            }
        })));
        cx.set("mouse.speed", 0.0);
        cx.set("mouse.accelProfile", "adaptive");
        cx.set("mouse.naturalScroll", false);
        cx.set("mouse.scrollSpeed", 1.0);
        cx.set("mouse.leftHanded", false);
        cx.set("mouse.middleEmulation", false);
        cx.set("mouse.focus", "hover");
        cx.set("mouse.boundaryMode", "corners");
        cx.set("mouse.cornerSize", 24);
    });
    p.group("").row(Row::new("Restore defaults").button("Restore defaults", restore));

    // ── More options ──
    p.more(cx);
    {
        let accel = cx.s("mouse.accelProfile");
        let av = ["adaptive", "flat"];
        let ac = cx.pick("mouse.accelProfile", &av);
        p.group("").row(Row::new("Pointer acceleration")
            .detail(if accel == "flat" { "The pointer moves the same distance however fast you move the mouse. Good for games and precise work." } else { "Faster movements carry the pointer further" })
            .segmented(&["On", "Off"], idx(&av, &accel), ac)
            .width(160.0));

        let mid = cx.b("mouse.middleEmulation");
        let mt = cx.toggle("mouse.middleEmulation");
        let paste = cx.b("mouse.middlePaste");
        let pt = cx.toggle("mouse.middlePaste");
        p.group("Buttons")
            .row(Row::new("Middle click with both buttons").detail("Press left and right together, for mice without a wheel button").switch(mid, mt))
            .row(Row::new("Paste with middle click").detail("A middle click pastes the last text you selected anywhere (Linux's selection clipboard). Off: only Ctrl+V pastes").switch(paste, pt));

        let available = feed(cx)["boundaryAvailable"].as_bool().unwrap_or(false);
        let mode = cx.s("mouse.boundaryMode");
        let modes = ["corners", "resistance", "capture", "off"];
        let labels: Vec<String> = ["Protect shared corners", "Edge resistance / push again", "Only during screen selection", "Off"].iter().map(|s| s.to_string()).collect();
        let current = modes.iter().position(|m| *m == mode).map_or(-1, |i| i as i32);
        let bm = cx.pick("mouse.boundaryMode", &modes);
        let corner = cx.i("mouse.cornerSize");
        let cs = cx.num("mouse.cornerSize", 1.0);
        p.group("Between displays")
            .footer(if available {
                "Applies to mice and trackpads. Deliberate focus warps still cross displays. During region selection, the pointer stays on the starting screen."
            } else {
                "Pointer boundaries need the updated Tessera compositor plugin. Screenshot bounds are protected even without it."
            })
            .row(Row::new("Pointer boundaries").choice(&labels, current, bm).width(260.0))
            .row(Row::new("Corner reach")
                .visible(mode == "corners")
                .detail(format!("{corner} logical pixels from each corner"))
                .slider(corner as f32, 4.0, 100.0, 0.0, cs)
                .words("Small", "Large")
                .width(240.0));
    }
    p.end_more();

    p.part(cx, "Trackpad", trackpad);
    // (only with one connected)
    if feed(cx)["tablets"].as_array().is_some_and(|t| !t.is_empty()) {
        p.part(cx, "Drawing tablet", tablets);
    }
}

/// One tablet's setting (kept by its name: tablet.devices)
fn with_tablet(all: &Value, name: &str, key: &str, v: Value) -> Value {
    let mut all = if all.is_object() { all.clone() } else { json!({}) };
    if !all[name].is_object() {
        all[name] = json!({});
    }
    all[name][key] = v;
    all
}
fn set_tablet(cx: &mut Ctx, name: &str, key: &str, v: Value) {
    let all = with_tablet(&cx.get("tablet.devices"), name, key, v);
    cx.set("tablet.devices", all);
}

/// Drawing tablets without a screen (the host's input/tablet.rs)
fn tablets(cx: &mut Ctx, p: &mut Page) {
    let list = feed(cx)["tablets"].as_array().cloned().unwrap_or_default();
    let displays = feed(cx)["displays"].as_array().cloned().unwrap_or_default();
    let all = cx.get("tablet.devices");
    let n = list.len();
    for (i, t) in list.iter().enumerate() {
        let name = t["name"].as_str().unwrap_or("").to_string();
        let set = all.get(&name).cloned().unwrap_or(Value::Null);
        let on = |k: &str| set[k] == true;
        let (yours, relative) = (t["yours"] == true, on("relative"));
        let flip = |cx: &mut Ctx, key: &'static str, now: bool| {
            let name = name.clone();
            cx.on(move |cx, _| set_tablet(cx, &name, key, json!(!now)))
        };

        let mut ids = vec!["all".to_string(), "focused".into()];
        let mut labels = vec!["All displays".to_string(), "The one in use".into()];
        for d in &displays {
            ids.push(d["description"].as_str().unwrap_or("").into());
            labels.push(d["label"].as_str().filter(|l| !l.is_empty()).or(d["description"].as_str()).unwrap_or("").into());
        }
        let chosen = set["display"].as_str().filter(|s| !s.is_empty()).unwrap_or("all").to_string();
        let gone = !ids.contains(&chosen);
        if gone {
            ids.push(chosen.clone());
            labels.push("Not connected".into());
        }
        let at = ids.iter().position(|x| *x == chosen).unwrap_or(0) as i32;
        let who = name.clone();
        let pick = cx.on(move |cx, a| {
            if let Some(id) = ids.get(a.i as usize) {
                set_tablet(cx, &who, "display", json!(id));
            }
        });
        let area = set["area"].as_f64().unwrap_or(100.0).clamp(20.0, 100.0);
        let who = name.clone();
        let sized = cx.on(move |cx, a| set_tablet(cx, &who, "area", json!((a.f as f64).round())));
        let (rel, keep, left) = (flip(cx, "relative", relative), flip(cx, "keepProportions", on("keepProportions")), flip(cx, "leftHanded", on("leftHanded")));

        let mut foot = if yours { "Set in your custom.lua, so these are off.".to_string() } else { String::new() };
        if !yours && i + 1 == n {
            foot = "Buttons on the pen and the tablet are set in your drawing app: Hyprland can't change them.".into();
        }
        let g = p.group(t["label"].as_str().unwrap_or(&name));
        g.footer(foot);
        g.row(Row::new("Move the pointer like a mouse").detail("From where it is, instead of to the same place on the display").switch(relative, rel).enabled(!yours));
        g.row(Row::new("Draws on")
            .visible(!relative)
            .detail(if gone { "That display isn't connected: until it is, the tablet covers all of them" } else if chosen == "focused" { "The tablet covers the display you're working on" } else { "What the whole tablet covers" })
            .choice(&labels, at, pick)
            .width(240.0)
            .enabled(!yours));
        if t["sized"] == true {
            g.row(Row::new("Keep proportions").visible(!relative).detail("A circle on the tablet is a circle on the display; part of the tablet isn't used").switch(on("keepProportions"), keep).enabled(!yours));
            g.row(Row::new("Area used")
                .visible(!relative)
                .detail(if area >= 100.0 { "All of it".to_string() } else { format!("The middle {area:.0}%: smaller hand movements") })
                .slider(area as f32, 20.0, 100.0, 5.0, sized)
                .words("Small", "Whole")
                .width(240.0)
                .enabled(!yours));
        }
        if t["turns"] == true {
            g.row(Row::new("Left-handed").detail("Turn the tablet around, so its buttons are on the right").switch(on("leftHanded"), left).enabled(!yours));
        }
    }
}

/// The trackpad (trackpad.qml)
pub fn trackpad(cx: &mut Ctx, p: &mut Page) {
    let pads = feed(cx)["touchpads"].as_array().map_or(0, Vec::len);
    let speed = cx.f("trackpad.speed");
    let sp = cx.num("trackpad.speed", 0.05);
    let tap = cx.b("trackpad.tapToClick");
    let drag = cx.b("trackpad.tapAndDrag");
    // One choice: off, tap to click, or tap to click and drag
    let tc = cx.on(|cx, a| {
        if a.i > 0 {
            cx.set("trackpad.tapAndDrag", a.i == 2);
        }
        cx.set("trackpad.tapToClick", a.i > 0);
    });
    let right = cx.s("trackpad.rightClick");
    let rv = ["twoFingers", "corner"];
    let rc = cx.pick("trackpad.rightClick", &rv);
    p.group("Point and click")
        .footer(if pads == 0 { "No trackpad found. These settings apply when one is connected." } else { "" })
        .row(Row::new("Tracking speed").slider(speed, -1.0, 1.0, 0.0, sp).words("Slow", "Fast").width(240.0))
        .row(Row::new("Tap to click")
            .detail(if !tap {
                "Press the trackpad down to click"
            } else if drag {
                "Tap with one finger to click; tap, then keep the finger down and move it to drag"
            } else {
                "Tap with one finger to click"
            })
            .segmented(&["Off", "Click", "Click and drag"], if !tap { 0 } else if drag { 2 } else { 1 }, tc)
            .width(260.0))
        .row(Row::new("Secondary click")
            .detail(if right == "corner" { "Click in the bottom-right corner" } else { "Click or tap with two fingers" })
            .segmented(&["Two fingers", "Bottom right"], idx(&rv, &right), rc)
            .width(240.0));

    let natural = cx.b("trackpad.naturalScroll");
    let nt = cx.toggle("trackpad.naturalScroll");
    let scroll = cx.f("trackpad.scrollSpeed");
    let ss = cx.num("trackpad.scrollSpeed", 0.05);
    p.group("Scrolling")
        .row(Row::new("Natural scrolling").detail("Content follows your fingers").switch(natural, nt))
        .row(Row::new("Scroll speed").slider(scroll, 0.2, 3.0, 0.0, ss).words("Slow", "Fast").width(240.0));

    let three = feed(cx)["keymap"]["threeFingerDrag"].as_bool().unwrap_or(false);
    let td = cx.on(move |cx, _| cx.ask("input", "threeFingerDrag", json!([!three])));
    p.group("").row(Row::new("Three-finger drag")
        .detail(if three { "Three fingers move the window under them; swipe with four to change spaces" } else { "Three fingers swipe between spaces" })
        .switch(three, td));

    let link = cx.link("mouse/gestures", "");
    p.group("").row(Row::link("Gestures", "mouse/gestures").icon("hand-swipe-right").detail("Swipe and pinch with several fingers: spaces, All Windows, apps").id(link));

    // ── More options ──
    p.more(cx);
    {
        let lock = cx.b("trackpad.dragLock");
        let lt = cx.toggle("trackpad.dragLock");
        let mid = cx.b("trackpad.middleClick");
        let mt = cx.toggle("trackpad.middleClick");
        let paste = cx.b("mouse.middlePaste");
        let pt = cx.toggle("mouse.middlePaste");
        let typing = cx.b("trackpad.disableWhileTyping");
        let tt = cx.toggle("trackpad.disableWhileTyping");
        p.group("Point and click")
            .row(Row::new("Drag lock").detail("A tap-drag keeps holding when you lift your finger, until you tap again").switch(lock, lt).enabled(tap && drag).faded(!(tap && drag)))
            .row(Row::new("Middle click").detail(if right == "corner" { "Click both bottom corners together" } else { "Click or tap with three fingers" }).switch(mid, mt))
            .row(Row::new("Paste with middle click").detail("A three-finger click pastes the last text you selected anywhere. Off: only Ctrl+V pastes").switch(paste, pt))
            .row(Row::new("Ignore the trackpad while typing").detail("Stops a resting palm from moving the pointer").switch(typing, tt));
    }
    p.end_more();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_tablet_keeps_its_own() {
        // (a name with a dot in it is a name, not a path)
        let a = with_tablet(&Value::Null, "tablet-v1.2-pen", "relative", json!(true));
        let b = with_tablet(&a, "other", "area", json!(60.0));
        let c = with_tablet(&b, "tablet-v1.2-pen", "display", json!("focused"));
        assert_eq!(c, json!({"tablet-v1.2-pen": {"relative": true, "display": "focused"}, "other": {"area": 60.0}}));
    }
}
