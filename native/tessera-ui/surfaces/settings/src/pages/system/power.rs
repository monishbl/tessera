//! Battery & Power (pages/power.qml) and Cool-down and performance
//! (power-cooldown.qml). The energy mode, who decided it, the battery, the
//! apps' energy and Cool-down's state are the shell's (feed.system.power,
//! feed.system.cooldown); switching the mode, Caffeine, the shell's
//! priority, quitting an app and Cool-down go through it (cx.ask). The
//! idle, lid and password settings are config.json's, applied by the shell.

use super::super::super::model::{btn, Ctx, Opt, Page, Row};
use super::health::{bar, chart};
use serde_json::{json, Value};

fn s(v: &Value) -> String {
    v.as_str().unwrap_or("").to_string()
}

/// The idle timers' choices (power.qml's Seconds): (seconds, label)
pub fn seconds_options(never: bool) -> Vec<(i64, String)> {
    let mut out = Vec::new();
    if never {
        out.push((0, "Never".to_string()));
    }
    for s in [60, 120, 180, 300, 600, 900, 1800, 3600] {
        out.push((s, if s < 3600 { format!("{} {}", s / 60, if s == 60 { "minute" } else { "minutes" }) } else { "1 hour".into() }));
    }
    out
}

/// A timer from the file that isn't one of the list's: said with its unit
/// ("45 seconds", "7.5 minutes"), not a bare "450"
pub fn odd_seconds(v: i64) -> String {
    if v < 60 {
        format!("{v} {}", if v == 1 { "second" } else { "seconds" })
    } else if v % 60 == 0 {
        format!("{} minutes", v / 60)
    } else {
        format!("{:.1} minutes", v as f64 / 60.0)
    }
}

/// "12 min of CPU" or "40 s of CPU"
pub fn cpu_time(seconds: f64) -> String {
    let min = (seconds / 60.0).round();
    if min >= 1.0 {
        format!("{min} min of CPU")
    } else {
        format!("{} s of CPU", seconds.round())
    }
}

/// The spans the energy list shows (Settings' own choice, not saved)
const ENERGY_SPANS: [&str; 3] = ["hour", "day", "week"];

fn energy_span(v: &str) -> &'static str {
    ENERGY_SPANS.iter().copied().find(|s| *s == v).unwrap_or("hour")
}

/// "12% · 40 min of CPU" (the share of all the CPU time counted in the
/// span); a report without shares (an older script) says the time alone
pub fn energy_detail(seconds: f64, share: f64) -> String {
    if share < 0.0 {
        return cpu_time(seconds);
    }
    let pct = if share >= 1.0 { format!("{}%", share.round()) } else { "Under 1%".into() };
    format!("{pct} · {}", cpu_time(seconds))
}

/// What the list counts, over how much of the span there's a record of
pub fn energy_footer(span: &str, minutes: i64, hours: i64, days: i64) -> String {
    let over = match span {
        "day" if hours > 0 && hours < 24 => format!("the last {}", if hours == 1 { "hour".to_string() } else { format!("{hours} hours") }),
        "day" => "the last 24 hours".into(),
        "week" if days > 0 && days < 7 => format!("the last {}", if days == 1 { "day".to_string() } else { format!("{days} days") }),
        "week" => "the last 7 days".into(),
        _ if minutes > 0 && minutes < 60 => format!("the last {minutes} minutes"),
        _ => "the last hour".into(),
    };
    format!("Share of energy use, measured as CPU time: each app's part of the processor time used over {over}. Screen, Wi-Fi and graphics aren't counted. A look every 5 minutes; kept only on this computer.")
}

/// The battery's level over the last 24 hours (battery-history.sh's
/// samples: time, percent, charging), one slot an hour: each hour's start
/// and its last reading, None for an hour with none
pub fn battery_hours(samples: &[(i64, f64, bool)], now: i64) -> Vec<(i64, Option<(f64, bool)>)> {
    let from = now - 86400;
    (0..24)
        .map(|i| {
            let start = from + i * 3600;
            let last = samples.iter().filter(|s| s.0 >= start && s.0 < start + 3600).max_by_key(|s| s.0).map(|s| (s.1.clamp(0.0, 100.0), s.2));
            (start, last)
        })
        .collect()
}

fn battery_samples(out: &str) -> Vec<(i64, f64, bool)> {
    out.lines()
        .filter_map(|l| {
            let f: Vec<&str> = l.split_whitespace().collect();
            Some((f.first()?.parse().ok()?, f.get(1)?.parse().ok()?, f.get(2) == Some(&"c")))
        })
        .collect()
}

/// The battery's level over the last day (the desktop widget's history,
/// UPower's record), read once while Settings is open
fn battery_chart(cx: &mut Ctx, p: &mut Page) {
    let v = cx.once("power.batteryHistory", || {
        let Some(script) = crate::util::asset("shell/assets/scripts/battery-history.sh") else { return json!("") };
        let out = std::process::Command::new("bash").arg(script).stdin(std::process::Stdio::null()).stderr(std::process::Stdio::null()).output();
        json!(out.map(|o| String::from_utf8_lossy(&o.stdout).into_owned()).unwrap_or_default())
    });
    let samples = battery_samples(v.as_str().unwrap_or(""));
    if samples.len() < 2 {
        return; // (no history: UPower keeps none, or it's still being read)
    }
    let now = tessera_core::util::now_ms() / 1000;
    let hours = battery_hours(&samples, now);
    let clock = super::health::clock(cx.clock24());
    let label = |t: i64| tessera_core::util::strftime(clock, t);
    let bars: Vec<Opt> = hours
        .iter()
        .map(|(t, r)| match r {
            Some((pct, charging)) => bar(pct / 100.0, format!("{} · {}%{}", label(*t), pct.round(), if *charging { ", charging" } else { "" }), 0),
            None => bar(0.0, format!("{} · no record", label(*t)), 3),
        })
        .collect();
    let last = samples.last().map(|s| s.1.round()).unwrap_or(0.0);
    let lo = samples.iter().map(|s| s.1).fold(100.0, f64::min).round();
    let hi = samples.iter().map(|s| s.1).fold(0.0, f64::max).round();
    p.group("Battery level").row(chart("Last 24 hours", format!("{last}% now"), "100%".into(), bars, "24 hours ago", format!("Battery level over the last 24 hours: {lo}% to {hi}%"), true, true));
}

/// A timer row: a Dropdown of durations for `power.<key>`
fn seconds_row(cx: &mut Ctx, label: &str, detail: &str, key: &str) -> Row {
    let path = format!("power.{key}");
    let opts = seconds_options(true);
    let v = cx.i(&path);
    // (a value not in the list shows itself, as Dropdown's String(value))
    let mut labels: Vec<String> = opts.iter().map(|o| o.1.clone()).collect();
    let mut values: Vec<Value> = opts.iter().map(|o| Value::from(o.0)).collect();
    let index = match opts.iter().position(|o| o.0 == v) {
        Some(i) => i as i32,
        None => {
            labels.push(odd_seconds(v));
            values.push(Value::from(v));
            labels.len() as i32 - 1
        }
    };
    let id = cx.pick_values(&path, values);
    Row::new(label).detail(detail).choice(&labels, index, id).width(160.0)
}

/// Which screens the idle dim reaches (host brightness.rs)
const DIM_WHICH: &str = "Other displays dim too when Tessera can set their brightness (Settings, Displays)";

/// The lid's choice (power.qml's Lid)
fn lid_row(cx: &mut Ctx, label: &str, detail: &str, key: &str) -> Row {
    let path = format!("power.{key}");
    let values = ["sleep", "lock", "nothing"];
    let v = cx.s(&path);
    let id = cx.pick(&path, &values);
    Row::new(label).detail(detail).segmented(&["Sleep", "Lock", "Do nothing"], values.iter().position(|x| *x == v).unwrap_or(0) as i32, id).width(260.0)
}

/// Battery saver's levels: 10% to 50% in steps of 5 (power.saverLevel)
pub fn saver_levels() -> Vec<i64> {
    (10..=50).step_by(5).collect()
}

/// Battery saver (the shell's: host power.rs, core saver.rs)
fn saver_group(cx: &mut Ctx, p: &mut Page, pw: &Value, ppd: bool) {
    let sv = &pw["saver"];
    let on = sv["on"].as_bool().unwrap_or(false);
    let values = ["off", "auto", "battery"];
    let mode = match cx.s("power.saver").as_str() {
        "off" => "off",
        "battery" => "battery",
        _ => "auto",
    };
    let mode_id = cx.pick("power.saver", &values);
    let level = cx.get("power.saverLevel").as_f64().map_or(20, |v| v.round() as i64).clamp(10, 50);
    let levels = saver_levels();
    let level_at = levels.iter().position(|l| *l >= level).unwrap_or(2);
    let level_id = cx.pick_values("power.saverLevel", levels.iter().map(|l| Value::from(*l)).collect());
    let labels: Vec<String> = levels.iter().map(|l| format!("{l}%")).collect();
    let profile = cx.b("power.saverProfile");
    let profile_id = cx.toggle("power.saverProfile");
    let off_id = cx.on(|cx, _| cx.ask("system", "saverToggle", Value::Null));
    let detail = match mode {
        "off" => "Only when you turn it on in Quick Settings".to_string(),
        "battery" => "Whenever the computer runs on battery".to_string(),
        _ => format!("On battery at {level}% or less, until you plug in"),
    };
    let g = p.group("Battery saver");
    g.footer("While it's on, the shell draws at most 60 frames a second, keeps animations short and still, uses frosted glass, and refreshes weather and calendars less often. Your Hyprland settings stay as they are.");
    g.row(Row::new("Battery saver is on").visible(on).detail("Until you plug in").button("Turn off", off_id));
    g.row(Row::new("Turn on battery saver").detail(detail).segmented(&["Off", "When low", "On battery"], values.iter().position(|v| *v == mode).unwrap_or(1) as i32, mode_id).width(300.0));
    g.row(Row::new("Turn on at").visible(mode == "auto").detail("It turns off again 5% above this").choice(&labels, level_at as i32, level_id).width(120.0));
    g.row(Row::new("Also use Low Power").visible(ppd).detail("Asks the system for its power-saver profile while battery saver is on").switch(profile, profile_id));
}

/// Battery & Power (power.qml)
pub fn power(cx: &mut Ctx, p: &mut Page) {
    let feed = cx.feed;
    let pw = &feed["system"]["power"];
    let ppd = pw["ppd"].as_bool().unwrap_or(false);
    let battery = pw["hasBattery"].as_bool().unwrap_or(false);
    let perf = pw["hasPerformance"].as_bool().unwrap_or(false);
    // (the battery service, energy modes or the idle timers not working: Health's rows)
    super::super::about::health::problems(cx, p, &["upower", "profiles", "hypridle"], "power");

    // ── Energy mode ──
    let mut rows = Vec::new();
    if !ppd {
        rows.push(Row::new(s(&pw["powerShort"])).detail(s(&pw["powerReason"])));
    } else {
        let why = s(&pw["why"]);
        let values = ["power-saver", "balanced", "performance"];
        let mode = s(&pw["mode"]);
        let id = cx.on(move |cx, a| {
            if let Some(v) = values.get(a.i.max(0) as usize) {
                cx.ask("system", "powerMode", json!([v]));
            }
        });
        let options: &[&str] = if perf { &["Low Power", "Balanced", "Performance"] } else { &["Low Power", "Balanced"] };
        rows.push(
            Row::new("Energy mode")
                .detail(if !why.is_empty() {
                    format!("Now {} · {why}", s(&pw["modeName"]))
                } else if perf {
                    String::new()
                } else {
                    "This computer has no Performance mode".into()
                })
                .segmented(options, values.iter().position(|v| *v == mode).unwrap_or(0) as i32, id)
                .width(if perf { 330.0 } else { 220.0 }),
        );
    }
    if pw["keepAwake"].as_bool().unwrap_or(false) {
        let id = cx.on(|cx, _| cx.ask("system", "caffeineOff", Value::Null));
        rows.push(Row::new("Keeping awake").detail(format!("Caffeine is on · {}", s(&pw["keepAwakeStatus"]).to_lowercase())).button("Turn off Caffeine", id));
    }
    let g = p.group("Energy mode");
    g.footer(if ppd { "Cool-down comes first while the computer is hot, then the battery saver, then your choice or Game Mode, whichever came last." } else { "" });
    for r in rows {
        g.row(r);
    }

    // Cool-down (a subpage), and the shell's priority (where ananicy-cpp runs)
    let pr = &pw["priority"];
    let pr_on = pr["on"].as_bool().unwrap_or(false);
    let pr_id = cx.on(move |cx, _| cx.ask("system", "shellPriority", json!([!pr_on])));
    let pr_err = s(&pr["error"]);
    let link = cx.link("power/cooldown", "");
    p.group("")
        .row(Row::link("Cool-down and performance", "power/cooldown").icon("thermometer-simple").detail("What Tessera turns down when the machine runs hot, and what stays loaded").id(link))
        .row(
            Row::new("Keep Tessera smooth when busy")
                .visible(pr["available"].as_bool().unwrap_or(false))
                .detail(if pr_err.is_empty() { "Panels and animations keep their speed while apps work hard. Asks ananicy-cpp to treat the shell as interactive.".to_string() } else { pr_err })
                .switch(pr_on, pr_id)
                .enabled(!pr["busy"].as_bool().unwrap_or(false)),
        );

    // ── Battery ──
    if battery {
        battery_chart(cx, p);
        let crit = cx.b("power.critical");
        let t = cx.toggle("power.critical");
        let guard = s(&pw["guardError"]);
        p.group("Battery")
            .footer(if guard.is_empty() { "It sleeps rather than shutting down, so your work is there when you plug in. This keeps working even if Tessera isn't running.".to_string() } else { guard })
            .row(Row::new("Critical battery").detail("Warn at 10% and 5%, sleep at 3% (even with Caffeine on)").switch(crit, t));
        saver_group(cx, p, pw, ppd);
    }

    // ── Idle ──
    let own = pw["ownHypridle"].as_bool().unwrap_or(false);
    if !own {
        let k = |a: &str, b: &str| if battery { a.to_string() } else { b.to_string() };
        // (logind says it can't sleep: a timer for it would do nothing)
        let sleeps = pw["canSleep"] != false;
        let rows = vec![
            seconds_row(cx, "Dim the screen after", DIM_WHICH, &k("idleDimBattery", "idleDimAc")),
            seconds_row(cx, "Turn the screen off after", "", &k("idleOffBattery", "idleOffAc")),
            seconds_row(cx, "Lock after", "The password is needed from then on", &k("idleLockBattery", "idleLockAc")),
            if sleeps {
                seconds_row(cx, "Sleep after", "", &k("idleSleepBattery", "idleSleepAc"))
            } else {
                Row::new("Sleep").detail("Its firmware or its settings don't offer it, so Sleep locks the screen").value("Not on this computer")
            },
        ];
        let g = p.group(if battery { "On battery" } else { "When you're away" });
        for r in rows {
            g.row(r);
        }
        if battery {
            let mut rows = vec![
                seconds_row(cx, "Dim the screen after", "", "idleDimAc"),
                seconds_row(cx, "Turn the screen off after", "", "idleOffAc"),
                seconds_row(cx, "Lock after", "", "idleLockAc"),
                seconds_row(cx, "Sleep after", "", "idleSleepAc"),
            ];
            rows.truncate(if sleeps { 4 } else { 3 });
            let g = p.group("On the charger");
            g.footer("Each step comes after the one before it. Apps that play video or calls keep the screen on.");
            for r in rows {
                g.row(r);
            }
        }
    } else {
        let file = super::super::about::tilde(&s(&pw["userHypridle"]));
        p.group("When you're away")
            .footer(format!("You have your own hypridle.conf ({file}), so its timers are used. Rename or remove it to set them here."))
            .row(Row::new("Using your own idle settings"));
    }

    // ── Lid and password ── (a tablet or a handheld has a battery and no lid)
    if battery && pw["hasLid"] != false {
        let rows = vec![
            // (always, on purpose: power_policy.rs lid_action. The choice
            // that was here did nothing; 24 Dec)
            Row::new("Closing the lid on battery").detail("Always, even with Caffeine on: awake in a bag it would overheat and run flat").value("Sleeps"),
            lid_row(cx, "Closing the lid on the charger", "", "lidAc"),
            lid_row(cx, "With another display connected", "On the charger", "lidExternal"),
            lid_row(cx, "With Caffeine on", "On the charger, instead of sleeping", "lidCaffeine"),
        ];
        let g = p.group("Lid and waking");
        g.footer("Lock and Do nothing keep the computer running with the lid closed (Wi-Fi, downloads and music carry on; the built-in screen goes off); with another display on, everything moves there and comes back when you open the lid. A critically low battery still sleeps. If Tessera isn't running, closing the lid sleeps, as it always has.");
        for r in rows {
            g.row(r);
        }
        // (no "Require the password after sleep": it always locks before
        // sleeping, audit #97)
    }

    // ── More options ──
    p.more(cx);
    {
        // (the older "Low Power when the battery is low" is Battery saver's
        // "Also use Low Power" now, #920: host common.rs saver_fold)
        let game = cx.b("power.gamePerformance");
        let gt = cx.toggle("power.gamePerformance");
        p.group("Energy mode")
            .row(
                Row::new("Game Mode uses Performance")
                    .visible(ppd)
                    .detail(if perf { "While Game Mode is on (Quick Settings)" } else { "This computer has no Performance mode" })
                    .switch(game, gt)
                    .enabled(perf),
            );

        // Apps using significant energy (the report runs while this page shows:
        // RustBridgeSystem.qml counts it in Power.energyUsers). What's measured
        // is CPU time, so it's said as a share of that, not as watts
        let track = cx.b("power.appEnergy");
        let tt = cx.on(move |cx, _| {
            cx.set("power.appEnergy", !track);
            // (as the QML: a fresh start when it's turned on)
            if !track {
                cx.ask("system", "clearEnergy", Value::Null);
            }
        });
        let span = energy_span(&cx.local_s("power.energySpan"));
        let pick_span = cx.on(|cx, a| cx.local_set("power.energySpan", ENERGY_SPANS.get(a.i.max(0) as usize).copied().unwrap_or("hour")));
        let list = match span {
            "day" => &pw["energyDay"],
            "week" => &pw["energyWeek"],
            _ => &pw["energyApps"],
        };
        let apps: Vec<(String, f64, f64)> = list.as_array().map(|a| a.iter().map(|x| (s(&x["key"]), x["seconds"].as_f64().unwrap_or(0.0), x["share"].as_f64().unwrap_or(-1.0))).collect()).unwrap_or_default();
        let shell = cx.shell;
        let entries = shell.get::<crate::services::apps::Apps>();
        cx.want("apps");
        let most = apps.first().map(|a| a.1).filter(|m| *m > 0.0).unwrap_or(1.0);
        let mut rows = vec![Row::new("Keep track").switch(track, tt)];
        if track {
            rows.push(Row::new("Show").segmented(&["Last hour", "Last 24 hours", "Last 7 days"], ENERGY_SPANS.iter().position(|v| *v == span).unwrap_or(0) as i32, pick_span).width(330.0));
        }
        if track && apps.is_empty() {
            rows.push(Row::new("Nothing has used much energy lately").detail("Apps show up here after they've kept the processor busy"));
        }
        if track {
            for (key, secs, share) in &apps {
                let (kind, ident) = key.split_once(':').map_or((key.as_str(), ""), |(k, i)| (k, i));
                let name = if kind == "proc" { None } else { entries.and_then(|e| e.entry_for(ident)).map(|e| e.name.clone()).filter(|n| !n.is_empty()) };
                let quit = if kind != "proc" {
                    let ident = ident.to_string();
                    Some(cx.on(move |cx, _| {
                        // (its unsaved work goes with it: asked first; audit #114)
                        if cx.confirmed(&format!("quitApp:{ident}"), "Press Quit again: work that isn't saved in it is lost") {
                            cx.ask("system", "quitApp", json!([ident.clone()]))
                        }
                    }))
                } else {
                    None
                };
                rows.push(
                    Row::new(name.unwrap_or_else(|| ident.to_string()))
                        .detail(energy_detail(*secs, *share))
                        .ctl("system", "energy", quit.unwrap_or_default())
                        .num((secs / most) as f32)
                        .data(vec![if kind != "proc" { btn("Quit") } else { btn("") }]),
                );
            }
        }
        let g = p.group("Apps using significant energy");
        g.footer(if !track {
            "Off: nothing is recorded.".to_string()
        } else {
            energy_footer(span, pw["energyMinutes"].as_i64().unwrap_or(0), pw["energyDayHours"].as_i64().unwrap_or(0), pw["energyWeekDays"].as_i64().unwrap_or(0))
        });
        for r in rows {
            g.row(r);
        }
    }
    p.end_more();
}

/// Cool-down and performance (power-cooldown.qml)
pub fn cooldown(cx: &mut Ctx, p: &mut Page) {
    p.title = "Cool-down and performance".into();
    let feed = cx.feed;
    let cd = &feed["system"]["cooldown"];
    let active = cd["active"].as_bool().unwrap_or(false);
    let why = s(&cd["why"]);
    let toggle = cx.on(|cx, _| cx.ask("system", "coolDownToggle", Value::Null));
    let hot = cx.b("cooling.whenHot");
    let action = cx.s("cooling.hotAction");
    let now = if !hot { "off" } else if action == "ask" { "ask" } else { "auto" };
    let values = ["off", "ask", "auto"];
    let hid = cx.on(move |cx, a| {
        let v = values[a.i.clamp(0, 2) as usize];
        if v != "off" {
            cx.set("cooling.hotAction", v);
        }
        cx.set("cooling.whenHot", v != "off");
    });
    let bat = cx.b("cooling.onBattery");
    let bt = cx.toggle("cooling.onBattery");
    let battery = feed["system"]["power"]["hasBattery"].as_bool().unwrap_or(false);
    p.group("Cool-down")
        .footer(if battery {
            "Less work for the processor and graphics, so the laptop runs cooler and lasts longer: all of this comes back when cool-down ends. Also in Quick Settings."
        } else {
            "Less work for the processor and graphics, so the computer runs cooler and quieter: all of this comes back when cool-down ends. Also in Quick Settings."
        })
        .row(Row::new("Cool-down").detail(if active { format!("On · {why}") } else if !why.is_empty() { why.clone() } else { "Off".into() }).switch(active, toggle))
        .row(
            Row::new("When the CPU is hot")
                .detail(if !hot {
                    "At the island's temperature alert (Notifications & Island → Island)"
                } else if action == "ask" {
                    "The island asks first; the question stays until you answer. Not now keeps it off until it cools."
                } else {
                    "Starts by itself; ends after 3 minutes well below the alert temperature"
                })
                .segmented(&["Off", "Ask", "Automatic"], values.iter().position(|v| *v == now).unwrap_or(0) as i32, hid)
                .width(240.0),
        )
        .row(Row::new("On battery").visible(battery).switch(bat, bt));

    p.more(cx);
    {
        let gvalues = ["keep", "frosted", "solid"];
        let glass = cx.s("cooling.glass");
        let gid = cx.pick("cooling.glass", &gvalues);
        let mut rows = vec![Row::new("Glass").visible(!cx.material).detail("During cool-down").segmented(&["Keep", "Frosted", "Solid"], gvalues.iter().position(|v| *v == glass).unwrap_or(0) as i32, gid).width(260.0)];
        for (key, label, detail, glass_only) in [
            ("lightBlur", "Lighter blur", "", true),
            ("shortAnimations", "Shorter animations", "", false),
            ("refreshDrop", "Lower refresh rate", "The laptop screen's lowest rate (48 Hz on most); apps draw fewer frames too. The screen goes black for a moment when it switches.", false),
            ("pauseLiveWallpaper", "Pause live wallpaper", "", false),
        ] {
            let path = format!("cooling.{key}");
            let on = cx.b(&path);
            let t = cx.toggle(&path);
            rows.push(Row::new(label).visible(!glass_only || !cx.material).detail(detail).switch(on, t));
        }
        let g = p.group("Cool-down");
        for r in rows {
            g.row(r);
        }
        // (no "Keep panels loaded" here: performance.keepPanelsLoaded is read
        // only by the QML shell's PanelLoader, so in the Rust shell the
        // switch did nothing; the QML Settings still has it)
        // (two or more GPUs, a laptop's Intel or AMD beside an NVIDIA: which
        // one the shell draws on; tessera_core::gpu)
        let gpus = tessera_core::gpu::gpus();
        if gpus.len() > 1 {
            let g = p.group("Performance");
            let mut labels = vec!["Low power (recommended)".to_string(), "Same as the desktop".to_string()];
            let mut values = vec!["low", "auto"];
            for (f, _) in &gpus {
                if !values.contains(f) {
                    labels.push(tessera_core::gpu::family_label(f).to_string());
                    values.push(f);
                }
            }
            let v = cx.s("performance.gpu");
            let index = values.iter().position(|x| *x == v).unwrap_or(0) as i32;
            let id = cx.pick("performance.gpu", &values);
            g.row(
                Row::new("Graphics processor")
                    .detail(gpu_detail(&v, tessera_core::gpu::desktop_family()))
                    .choice(&labels, index, id)
                    .width(240.0),
            );
        }
    }
    p.end_more();
}

/// The Graphics processor row's detail: what the choice does, and a warning
/// when it isn't the GPU the desktop draws on (`desktop`: its family)
fn gpu_detail(choice: &str, desktop: Option<&str>) -> String {
    let base = "Which GPU draws Tessera. Low power uses the built-in graphics, which normally drives the screen too: smooth, and the other GPU can sleep. If animations are too slow there, Tessera offers to switch. Takes effect the next time Tessera starts";
    match desktop {
        Some(d) if !matches!(choice, "" | "low" | "auto") && choice != d => format!(
            "The desktop draws on the {} GPU: on the {} GPU every frame has to be copied across, which costs power and can stutter or leave panels blank. {base}",
            tessera_core::gpu::family_label(d),
            tessera_core::gpu::family_label(choice)
        ),
        _ => base.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn energy_is_said_as_a_share_of_cpu_time() {
        assert_eq!(energy_detail(2400.0, 12.4), "12% · 40 min of CPU");
        assert_eq!(energy_detail(20.0, 0.4), "Under 1% · 20 s of CPU");
        assert_eq!(energy_detail(20.0, -1.0), "20 s of CPU");
        assert_eq!(energy_span("week"), "week");
        assert_eq!(energy_span("nonsense"), "hour");
        assert!(energy_footer("day", 0, 24, 0).contains("over the last 24 hours"));
        assert!(energy_footer("day", 0, 3, 0).contains("over the last 3 hours"));
        assert!(energy_footer("week", 0, 0, 1).contains("over the last day"));
        assert!(energy_footer("week", 0, 0, 7).contains("over the last 7 days"));
        assert!(energy_footer("hour", 20, 0, 0).contains("over the last 20 minutes"));
        assert!(energy_footer("hour", 20, 0, 0).starts_with("Share of energy use, measured as CPU time"));
    }

    #[test]
    fn battery_history_reads_one_level_an_hour() {
        let now = 1_000_000;
        let from = now - 86400;
        let s = battery_samples(&format!("{} 80 d\n{} 75 d\nbad line\n{} 90 c\n", from + 60, from + 1800, now - 100));
        assert_eq!(s.len(), 3);
        let h = battery_hours(&s, now);
        assert_eq!(h.len(), 24);
        assert_eq!(h[0], (from, Some((75.0, false)))); // (the hour's last reading)
        assert_eq!(h[1], (from + 3600, None));
        assert_eq!(h[23].1, Some((90.0, true)));
        // (readings older than a day are left out)
        assert!(battery_hours(&[(from - 10, 50.0, false)], now).iter().all(|x| x.1.is_none()));
    }

    #[test]
    fn odd_timers_say_their_unit() {
        assert_eq!(odd_seconds(45), "45 seconds");
        assert_eq!(odd_seconds(450), "7.5 minutes");
        assert_eq!(odd_seconds(1200), "20 minutes");
    }

    #[test]
    fn graphics_choice_warns_off_the_desktops_gpu() {
        assert!(gpu_detail("nvidia", Some("intel")).starts_with("The desktop draws on the Intel GPU: on the NVIDIA GPU"));
        assert!(gpu_detail("low", Some("intel")).starts_with("Which GPU"));
        assert!(gpu_detail("intel", Some("intel")).starts_with("Which GPU"));
        assert!(gpu_detail("nvidia", None).starts_with("Which GPU"));
    }

    #[test]
    fn idle_choices_as_the_qml_lists_them() {
        let o = seconds_options(true);
        assert_eq!(o[0], (0, "Never".to_string()));
        assert_eq!(o[1], (60, "1 minute".to_string()));
        assert_eq!(o[2], (120, "2 minutes".to_string()));
        assert_eq!(o.last().unwrap(), &(3600, "1 hour".to_string()));
        assert_eq!(seconds_options(false).len(), 8);
    }

    #[test]
    fn cpu_time_reads_naturally() {
        assert_eq!(cpu_time(20.0), "20 s of CPU");
        // (as the QML rounds: 40 s is "1 min")
        assert_eq!(cpu_time(40.0), "1 min of CPU");
        assert_eq!(cpu_time(720.0), "12 min of CPU");
    }
}
