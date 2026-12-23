//! Appearance (pages/appearance.qml) and its Glass subpage
//! (pages/appearance-glass.qml; "Match apps" in Material), with the look
//! previews (shell/common/LookPreview.qml, drawn in settings-look.slint).

use super::super::super::model::{btn, color, Action, Ctx, Opt, Page, Row};
use super::super::keys;
use super::{amounts, feed, idx, palette, time_short, wallpaper_path};
use serde_json::{json, Value};

/// "6:30 AM" or "06:30" for minutes since midnight (Focus.fmt, TimeFormat.hm)
pub fn hm(minutes: i64, h24: bool) -> String {
    let (h, m) = ((minutes / 60).rem_euclid(24), minutes.rem_euclid(60));
    if h24 {
        format!("{h:02}:{m:02}")
    } else {
        format!("{}:{m:02} {}", (h + 11) % 12 + 1, if h < 12 { "AM" } else { "PM" })
    }
}

/// The two looks with the preview's data: [glass, material, palette…]
fn look_data(cx: &Ctx) -> Vec<Opt> {
    let look = cx.s("appearance.look");
    let mut d = vec![Opt::new("Glass").id("glass").on(look != "material"), Opt::new("Material").id("material").on(look == "material")];
    d.extend(palette(cx));
    d
}

fn choose_look(cx: &mut Ctx, look: &str) {
    if cx.s("appearance.look") == look {
        return;
    }
    // (the shell sets it and restarts in that look behind the switching screen)
    cx.ask("look", "switchLook", json!([look]));
}

/// The installed icon themes (not cursor themes), as Appearance lists them
const ICON_THEMES: &str = "for d in \"${XDG_DATA_HOME:-$HOME/.local/share}/icons\" \"$HOME/.local/share/icons\" \"$HOME/.icons\" /usr/local/share/icons /usr/share/icons; do for t in \"$d\"/*/index.theme; do [ -f \"$t\" ] && grep -q '^Directories=' \"$t\" && basename \"$(dirname \"$t\")\"; done; done | grep -vx hicolor | sort -u";

/// The menu icon's choices: (value, icon, name)
pub const MENU_ICONS: [(&str, &str, &str); 18] = [
    ("tessera", "circle-wavy", "Badge"),
    ("distro", "", ""),
    ("linux", "linux-logo", "Linux"),
    ("command", "command", "Command"),
    ("terminal", "terminal-window", "Terminal"),
    ("cpu", "cpu", "Chip"),
    ("atom", "atom", "Atom"),
    ("planet", "planet", "Planet"),
    ("rocket", "rocket-launch", "Rocket"),
    ("star", "star-four", "Sparkle"),
    ("lightning", "lightning", "Bolt"),
    ("flame", "flame", "Flame"),
    ("leaf", "leaf", "Leaf"),
    ("snowflake", "snowflake", "Snowflake"),
    ("moon", "moon-stars", "Night"),
    ("cat", "cat", "Cat"),
    ("ghost", "ghost", "Ghost"),
    ("alien", "alien", "Alien"),
];

/// The emoji styles: id, package, family (EmojiFont.qml's styles)
const EMOJI: &[(&str, &str, &str)] = &[("android", "noto-fonts-emoji", "noto color emoji"), ("apple", "ttf-apple-emoji", "apple color emoji"), ("windows", "ttf-fluent-emoji", "fluent emoji color")];

/// Which emoji styles' fonts are installed ({id: true}), from fc-list (off the UI thread: Ctx::once)
fn emoji_fonts() -> Value {
    let out = super::super::super::model::Ctx::run(&["fc-list", ":", "family"]);
    let mut found = serde_json::Map::new();
    for line in out.lines() {
        for fam in line.split(',') {
            let f = fam.trim().to_lowercase().replace("fluentemoji", "fluent emoji").replace("emojicolor", "emoji color");
            for (id, _, family) in EMOJI {
                if f == *family {
                    found.insert(id.to_string(), Value::Bool(true));
                }
            }
        }
    }
    Value::Object(found)
}

/// /etc/os-release's name and logo (SystemInfo.osName, .osLogo)
pub fn os_release() -> (String, String) {
    // (read once: the page is built again after every change)
    static OS: std::sync::OnceLock<(String, String)> = std::sync::OnceLock::new();
    OS.get_or_init(read_os_release).clone()
}

fn read_os_release() -> (String, String) {
    let text = std::fs::read_to_string("/etc/os-release").or_else(|_| std::fs::read_to_string("/usr/lib/os-release")).unwrap_or_default();
    let field = |k: &str| -> String {
        text.lines().find_map(|l| l.strip_prefix(&format!("{k}="))).map(|v| v.trim().trim_matches('"').to_string()).unwrap_or_default()
    };
    let name = [field("PRETTY_NAME"), field("NAME")].into_iter().find(|s| !s.is_empty()).unwrap_or_else(|| "Your distro".into());
    (name, field("LOGO"))
}

/// Circle to Search's edge light (screentools/src/edgefx.rs: the same
/// values; the assistant's light too): (value, name, what it looks like)
pub const GLOWS: [(&str, &str, &str); 6] = [
    ("dots", "Dot ripple", "A ripple from the pointer lights a faint dot grid, then a dotted rim breathes"),
    ("siri", "Glow", "A thick soft glow whose inner edge waves"),
    ("gemini", "Pool", "Light pooled along the bottom, its top edge breathing"),
    ("ripple", "Ripple to rim", "Rings spread from the pointer; the edge lights where they land"),
    ("vignette", "Colour vignette", "Soft colour in the corners, a wavy glow between them"),
    ("bands", "Bands", "Colour bands flowing round the edges"),
];

pub fn appearance(cx: &mut Ctx, p: &mut Page) {
    look_answers(cx);
    // "Glass effect is off", first, while the plugin isn't working
    super::glassplugin::top(cx, p);
    let h24 = cx.clock24();
    let wall = wallpaper_path(cx);
    let wall_img = if wall.is_empty() { None } else { cx.picture(&wall, 640, 400) };
    let look = cx.s("appearance.look");
    let choose = cx.on(|cx, a| {
        let l = if a.i == 1 { "material" } else { "glass" };
        choose_look(cx, l);
    });

    // Material: two large preview cards across the page
    if cx.material {
        let d = look_data(cx);
        let b = p.custom("look", "look-cards");
        b.data(d).id(choose.clone()).title("Look").text("Material (experimental), after Google's Material 3 Expressive: tonal colour from your wallpaper, bold shapes, springy motion. Switching restarts the shell; apps keep running.");
        b.footer = time_short(h24);
        if let Some(i) = wall_img.clone() {
            b.image(i);
        }
    }

    let mut rows = Vec::new();
    // Glass: small thumbnails, when the Material look's files are there
    if !cx.material && crate::util::asset("material/shell.qml").is_some() {
        let mut r = Row::new("Look")
            .detail(if look == "material" {
                "Material (experimental), after Google's Material 3 Expressive. Switching restarts the shell; apps keep running."
            } else {
                "Glass. Material (experimental) follows Google's Material 3 Expressive; switching restarts the shell, apps keep running."
            })
            .ctl("look", "look-thumbs", choose.clone())
            .data(look_data(cx))
            .text_value(time_short(h24));
        if let Some(i) = wall_img.clone() {
            r = r.image(i);
        }
        rows.push(r);
    }

    let mode = cx.s("appearance.mode");
    let modes = ["light", "dark", "auto"];
    let detail = if mode == "auto" {
        let (rise, set) = (feed(cx)["sunrise"].as_i64().unwrap_or(390), feed(cx)["sunset"].as_i64().unwrap_or(1110));
        format!("Light from sunrise ({}) to sunset ({})", hm(rise, h24), hm(set, h24))
    } else {
        String::new()
    };
    let mp = cx.pick("appearance.mode", &modes);
    rows.push(Row::new("Appearance").detail(detail).segmented(&["Light", "Dark", "Auto"], idx(&modes, &mode), mp).width(260.0));

    // Time format: the system language's (audit #372), or 12/24-hour. A
    // choice goes to clock24 too, for what reads only that (the lock, the
    // login screen, the QML fallback); Auto clears it (an older clock24 true
    // reads as 24-hour: tessera_core::locale::clock24)
    let hours = ["auto", "12", "24"];
    let chosen = match cx.s("appearance.clockHours").as_str() {
        "12" => "12",
        "24" => "24",
        _ if cx.b("appearance.clock24") => "24",
        _ => "auto",
    };
    let hp = cx.on(move |cx, a| {
        let v = hours.get(a.i.max(0) as usize).copied().unwrap_or("auto");
        cx.set("appearance.clockHours", v);
        cx.set("appearance.clock24", v == "24");
    });
    let auto = if tessera_core::locale::system_clock24() { "24-hour" } else { "12-hour" };
    rows.push(
        Row::new("Time format")
            .detail(format!("Clocks, events and alarms show {}{}", if h24 { "17:30" } else { "5:30 PM" }, if idx(&hours, &chosen) == 0 { format!(" (Auto: {auto}, from your system's language)") } else { String::new() }))
            .segmented(&["Auto", "12-hour", "24-hour"], idx(&hours, &chosen), hp)
            .width(300.0),
    );
    // The calendars' first weekday (audit #372 #512 #875)
    let starts = ["auto", "monday", "sunday", "saturday"];
    let ws = cx.s("appearance.weekStart");
    let wp = cx.pick("appearance.weekStart", &starts);
    let wdetail = if idx(&starts, &ws) == 0 { format!("Auto: {}, from your system's language", tessera_core::locale::day_name(tessera_core::locale::system_week_start(), false)) } else { "Calendars start their weeks on this day".to_string() };
    rows.push(Row::new("Week starts on").detail(wdetail).segmented(&["Auto", "Monday", "Sunday", "Saturday"], idx(&starts, &ws), wp).width(360.0));

    let style = cx.s("appearance.iconStyle");
    let (values, options, w): (Vec<&str>, Vec<&str>, f32) = if cx.material {
        (vec!["default", "themed", "dark", "clear", "tinted", "auto"], vec!["Default", "Themed", "Dark", "Clear", "Tinted", "Auto"], 400.0)
    } else {
        (vec!["default", "dark", "clear", "tinted", "auto"], vec!["Default", "Dark", "Clear", "Tinted", "Auto"], 340.0)
    };
    let shown = effective_icon_style(&style, cx.material);
    let detail = match style.as_str() {
        "look" => if cx.material { "Your apps' own logos in your colours, like Android's themed icons" } else { "Your apps' own logos, frosted and clear" },
        "themed" => if cx.material { "In your colours, like Android's themed icons" } else { "" },
        "dark" => "Dark backgrounds, colourful artwork",
        "clear" => "Frosted and colourless",
        "tinted" => "Tinted with the accent colour",
        "auto" => "Dark icons in dark mode",
        _ => "",
    };
    let ip = cx.pick("appearance.iconStyle", &values);
    rows.push(Row::new("App icons").detail(detail).segmented(&options, idx(&values, shown), ip).width(w));

    if cx.material {
        // Seeds: Material's baseline purple and a hue wheel (right to left, as the QML's Flow)
        let seeds = ["wallpaper", "#6750A4", "#B3261E", "#C26A00", "#8A7D00", "#386A20", "#006A6A", "#0061A4", "#7D5260"];
        let chosen = cx.s("appearance.materialSeed");
        let wall_seed = feed(cx)["seed"].as_str().unwrap_or("#6750A4").to_string();
        let rev: Vec<&str> = seeds.iter().rev().copied().collect();
        let sw: Vec<Opt> = rev
            .iter()
            .map(|s| {
                let o = Opt::new(if *s == "wallpaper" { "Wallpaper" } else { *s }).on(chosen == *s).color(color(if *s == "wallpaper" { &wall_seed } else { s }));
                if *s == "wallpaper" { o.icon("image") } else { o }
            })
            .collect();
        let pick = cx.pick("appearance.materialSeed", &rev);
        rows.push(Row::new("Colours from").detail(if chosen == "wallpaper" { "Your wallpaper, like Material You" } else { "This colour" }).swatches(sw, pick));

        let styles = ["tonalSpot", "vibrant", "expressive", "neutral"];
        let st = cx.s("appearance.materialStyle");
        let sp = cx.pick("appearance.materialStyle", &styles);
        rows.push(Row::new("Colour style")
            .detail(match st.as_str() {
                "tonalSpot" => "Calm: one colour with soft companions",
                "vibrant" => "Saturated colours throughout",
                "expressive" => "Playful: contrasting companion colours",
                "neutral" => "Nearly grey, a hint of colour",
                _ => "",
            })
            .segmented(&["Tonal", "Vibrant", "Expressive", "Neutral"], idx(&styles, &st), sp)
            .width(340.0));

        // (one control, its left end solid: Reduce transparency shows as solid)
        let reduce = cx.b("appearance.reduceTransparency");
        let tr = cx.shell.look.transparency;
        let detail = if reduce {
            "Solid: Reduce transparency is on. Slide to let the desktop show through.".to_string()
        } else if tr > 0.0 {
            format!("{}%: panels, menus, tiles and buttons show the blurred desktop behind them", (tr * 100.0).round())
        } else {
            "Solid. Slide to let the blurred desktop show through panels, menus, tiles and buttons".to_string()
        };
        let tp = cx.on(|cx, a| {
            cx.set_num("appearance.materialTransparency", (a.f as f64 * 20.0).round() / 20.0);
            if a.f > 0.0 {
                cx.set("appearance.reduceTransparency", false);
            }
        });
        rows.push(Row::new("Transparency").detail(detail).slider(if reduce { 0.0 } else { cx.f("appearance.materialTransparency") }, 0.0, 1.0, 0.0, tp).width(220.0));
    } else {
        let names = ["wallpaper", "graphite", "green", "yellow", "orange", "red", "pink", "purple", "blue"];
        let chosen = cx.s("appearance.accent");
        let wall_accent = feed(cx)["accent"].as_str().map(str::to_string).unwrap_or_else(|| crate::theme::accent_hex("blue", cx.dark));
        let rev: Vec<&str> = names.iter().rev().copied().collect();
        let dark = cx.dark;
        let sw: Vec<Opt> = rev
            .iter()
            .map(|n| {
                let c = if *n == "wallpaper" { wall_accent.clone() } else { crate::theme::accent_hex(n, dark) };
                let o = Opt::new(*n).on(chosen == *n).color(color(&c));
                if *n == "wallpaper" { o.icon("image") } else { o }
            })
            .collect();
        let pick = cx.pick("appearance.accent", &rev);
        rows.push(Row::new("Accent colour").detail(if chosen == "wallpaper" { "Following the wallpaper" } else { "" }).swatches(sw, pick));
    }
    let g = p.group("");
    for r in rows {
        g.row(r);
    }

    let gm = super::super::glass_material(cx);
    let value = match gm.as_str() {
        "liquid" => "Glass",
        "frosted" => "Frost",
        "solid" => "Solid",
        "custom" => "Custom",
        _ => "",
    };
    let l1 = cx.link("appearance/glass", "");
    let l2 = cx.link("appearance/glass", "");
    p.group("")
        .row(Row::link("Glass", "appearance/glass").visible(!cx.material).icon("drop-half").detail("Material, frost, lens and which apps match it").value(value).id(l1))
        .row(Row::link("Match apps", "appearance/glass").visible(cx.material).icon("paint-brush").detail("Colour GTK and Qt apps, terminals and browsers to match").id(l2));
    // Tessera's desktop look: app fonts, Qt style, terminal (desktop-look.py)
    super::desktoplook::group(cx, p);

    let reduce = cx.b("appearance.reduceTransparency");
    let rt = cx.toggle("appearance.reduceTransparency");
    let motion = cx.b("appearance.reduceMotion");
    let rm = cx.toggle("appearance.reduceMotion");
    let level = cx.shell.look.contrast.min(2) as usize;
    let cp = cx.on(|cx, a| {
        let v = ["standard", "higher", "maximum"];
        if let Some(x) = v.get(a.i.max(0) as usize) {
            cx.set("appearance.contrast", *x);
            cx.set("appearance.increaseContrast", false); // (the old switch)
        }
    });
    // Circle to Search's edge light (its AI parts: AI & Sidebar → Circle to Search)
    let glow = cx.s("circle.glow");
    let gi = GLOWS.iter().position(|g| g.0 == glow).unwrap_or(0);
    let gp = cx.on(|cx, a| {
        if let Some(g) = GLOWS.get(a.i.max(0) as usize) {
            cx.set("circle.glow", g.0);
        }
    });
    let glow_names: Vec<String> = GLOWS.iter().map(|g| g.1.to_string()).collect();
    p.group("Circle to Search")
        .row(Row::new("Edge light").detail(GLOWS[gi].2).choice(&glow_names, gi as i32, gp).width(220.0))
        .row(Row::link("Search and translate", "ai/circle").icon("selection").detail("Circle to Search's web search, translation and AI, in AI & Sidebar"));

    p.group("Accessibility")
        .row(Row::new("Reduce transparency").visible(!cx.material).detail("Solid surfaces instead of glass, whatever the material above").switch(reduce, rt))
        .row(Row::new("Reduce motion").detail("Fades instead of movement: island alerts, connecting a display (windows move without gliding) and the morning screen").switch(motion, rm))
        .row(Row::new("Text contrast")
            .detail(["Light secondary text, the standard look", "Easier-to-read text, icons and controls", "The clearest text, icons and controls"][level])
            .segmented(&["Standard", "Higher", "Maximum"], level as i32, cp)
            .width(280.0));

    share(cx, p);

    // ── More options ──
    p.more(cx);
    {
        // (the style drawn: "look", the default, is Clear in Glass)
        let istyle = effective_icon_style(&cx.s("appearance.iconStyle"), cx.material).to_string();
        let ic = cx.num("appearance.iconContrast", 0.01);
        let icv = cx.f("appearance.iconContrast");
        // Emoji: the font, and Install when it's missing
        let estyle = cx.s("emoji.style");
        let evalues = ["android", "apple", "windows"];
        let fonts = cx.once("look.emojiFonts", emoji_fonts);
        let available = feed(cx)["emojiAvailable"].as_bool().unwrap_or_else(|| fonts[estyle.as_str()].as_bool().unwrap_or(estyle == "android"));
        let pkg = feed(cx)["emojiPackage"].as_str().map(str::to_string).unwrap_or_else(|| EMOJI.iter().find(|e| e.0 == estyle).map_or("", |e| e.1).to_string());
        let ep = cx.on(move |cx, a| {
            if a.i == 100 {
                let s = cx.s("emoji.style");
                cx.ask("look", "installEmoji", json!([s.clone()]));
                // (EmojiFont.install: looked for again every 5 s for two
                // minutes, so the row updates when the terminal's done)
                cx.spawn("look.emojiFonts", move || {
                    let mut f = emoji_fonts();
                    for _ in 0..24 {
                        if f[s.as_str()] == true {
                            break;
                        }
                        std::thread::sleep(std::time::Duration::from_secs(5));
                        f = emoji_fonts();
                    }
                    f
                });
            } else if let Some(v) = evalues.get(a.i.max(0) as usize) {
                cx.set("emoji.style", *v);
            }
        });
        let mut emoji = Row::new("Emoji")
            .detail(if available { format!("In the emoji picker ({}) and Search", super::super::input::keymap::said(cx, "emoji", "SUPER .")) } else { format!("{pkg} isn't installed; showing Noto until it is") })
            .ctl("look", "emoji", ep)
            .text_value("Install font");
        emoji.on = available;
        emoji.opts = ["Noto", "Apple", "Fluent"].iter().map(|o| Opt::new(*o)).collect();
        emoji.index = idx(&evalues, &estyle);
        p.group("")
            .row(Row::new("Icon contrast")
                .visible(istyle == "clear" || istyle == "tinted")
                .detail("How clearly each logo stands out from its tile; every logo is also evened out on its own")
                .slider(icv, 0.0, 1.0, 0.0, ic)
                .width(220.0))
            .row(emoji);

        // Menu icon, icon theme, shortcut symbols
        let (os_name, os_logo) = os_release();
        let menu_icon = cx.s("appearance.menuIcon");
        let logo = if os_logo.is_empty() { None } else { super::theme_icon(&[os_logo.as_str()]) };
        let icons: Vec<Opt> = MENU_ICONS
            .iter()
            .map(|(v, icon, name)| {
                let on = menu_icon == *v || (*v == "tessera" && (menu_icon == "circle" || menu_icon == tessera_core::old_names::SETTING_VALUE));
                let name = if *v == "distro" { os_name.clone() } else { name.to_string() };
                let mut o = Opt::new(name).icon(if icon.is_empty() { "linux-logo" } else { icon }).on(on).id(*v);
                if *v == "distro" {
                    if let Some(i) = logo.clone() {
                        o = o.image(i);
                    }
                }
                o
            })
            .collect();
        let mp = cx.on(|cx, a| {
            if let Some((v, _, _)) = MENU_ICONS.get(a.i.max(0) as usize) {
                cx.set("appearance.menuIcon", *v);
            }
        });
        let themes: Vec<String> = cx
            .once("look.iconThemes", || Value::from(Ctx::run(&["sh", "-c", ICON_THEMES])))
            .as_str()
            .unwrap_or("")
            .lines()
            .filter(|l| !l.is_empty())
            .map(str::to_string)
            .collect();
        let mut opts = vec!["Automatic".to_string()];
        opts.extend(themes.iter().cloned());
        let cur = cx.s("appearance.iconTheme");
        let index = if cur.is_empty() { 0 } else { themes.iter().position(|t| *t == cur).map_or(-1, |i| i as i32 + 1) };
        let tp = cx.on(move |cx, a| {
            let v = if a.i <= 0 { String::new() } else { themes.get(a.i as usize - 1).cloned().unwrap_or_default() };
            if v == cx.s("appearance.iconTheme") {
                return;
            }
            cx.set("appearance.iconTheme", v);
            cx.ask("look", "repairShell", Value::Null); // (after the setting is saved)
        });
        let ks = cx.s("appearance.keySymbols");
        let kvals = ["auto", "mac", "windows", "linux"];
        let kp = cx.pick("appearance.keySymbols", &kvals);
        let example = keys::combo(&*cx.cfg, "SUPER CTRL F");
        p.group("Menu bar and shortcuts")
            .footer(format!(
                "The icon opens the system menu. Shortcut symbols are how keys are written in menus, Settings and the cheatsheet{}",
                if ks == "auto" { "; Auto follows the icon: Command uses ⌘ ⌃ ⌥ ⇧, others Super Ctrl Alt." } else { "." }
            ))
            .row(Row::new("Menu icon").ctl("look", "menu-icons", mp).data(icons))
            .row(Row::new("Icon theme")
                .detail("App icons in the dock, App Drawer, Search and Overview. Changing it restarts the shell; apps keep running.")
                .choice(&opts, index, tp)
                .width(220.0))
            .row(Row::new("Shortcut symbols").detail(format!("e.g. {example}")).segmented(&["Auto", "⌘ macOS", "Windows", "Linux"], idx(&kvals, &ks), kp).width(300.0));
    }
    p.end_more();
}

// ── Share a look ────────────────────────────────────────────────────────
// A .tessera-look file (settings-backup.py export --look-only, import):
// only the look's settings (its LOOK_KEYS: accent, glass, icons, the lock
// clock, the dock's size) and the wallpaper's pictures; applying one keeps
// a copy of what it replaced (Undo: restore --no-undo). A look may come
// with its minisign signature beside it ("<file>.minisig"); the helper
// says whose (docs/look-packs.md): an author in the keyring
// (trusted-authors.json, Tessera's own key always), an unknown one (trust
// their key here, after their .pub file checks the signature, or apply it
// anyway), or none (apply anyway). A signature that doesn't match is
// refused by the helper whatever is asked. No catalogue of looks yet.

/// A look's signature (the helper's `signature`) in words: (title, detail)
pub fn signature_words(sig: &Value, author: &str) -> (String, String) {
    use super::super::about::s;
    let id = s(&sig["key_id"]);
    let who = if author.is_empty() { "this author".to_string() } else { author.to_string() };
    match s(&sig["state"]).as_str() {
        "trusted" => (format!("Signed by {}", s(&sig["name"])), format!("You trust this author's key ({id}).")),
        "unknown" if sig["verified"] == true => (
            format!("Trust {who}?"),
            format!("The signature checks with this key ({id}). Looks signed with it will apply without asking. Check the key with whoever made the look first."),
        ),
        "unknown" => (
            format!("Signed by an unknown author (key {id})"),
            format!("Trust… asks for {who}'s public key (a .pub file) and checks the signature with it."),
        ),
        _ => ("Not signed".into(), "Anyone could have made or changed it. A look can only change how Tessera looks.".into()),
    }
}

/// The buttons under "Apply …?" for a signature (the first is Cancel, the
/// last the main one)
pub fn apply_choices(sig: &Value) -> Vec<&'static str> {
    match sig["state"].as_str().unwrap_or("") {
        "trusted" => vec!["Cancel", "Apply"],
        "unknown" if sig["verified"] == true => vec!["Cancel", "Apply anyway", "Trust and apply"],
        "unknown" => vec!["Cancel", "Apply anyway", "Trust…"],
        _ => vec!["Cancel", "Apply anyway"],
    }
}

/// What a look file holds, in a sentence
pub fn describe_look(i: &Value, h24: bool) -> String {
    use super::super::about::s;
    let mut parts = Vec::new();
    let author = s(&i["author"]);
    if !author.is_empty() {
        parts.push(format!("By {author}"));
    }
    let look = s(&i["look"]);
    if !look.is_empty() {
        parts.push(format!("{} look", if look == "material" { "Material" } else { "Glass" }));
    }
    let accent = s(&i["accent"]);
    if !accent.is_empty() {
        parts.push(format!("{} accent", if accent == "wallpaper" { "Wallpaper" } else { accent.as_str() }));
    }
    let n = i["settings"].as_i64().unwrap_or(0);
    parts.push(format!("{n} {}", if n == 1 { "setting" } else { "settings" }));
    let pics = i["pictures"].as_i64().unwrap_or(0);
    if pics > 0 {
        parts.push(if pics == 1 { "a wallpaper".to_string() } else { format!("{pics} wallpapers") });
    }
    let c = super::super::about::about::created(&s(&i["created"]), h24);
    format!("{}{}", parts.join(" · "), if c.is_empty() { ".".to_string() } else { format!(". Made {c}.") })
}

/// The helper's answers that came in since the page was last built
fn look_answers(cx: &mut Ctx) {
    use super::super::about::about::{config_dir, follow, helper};
    use super::super::about::{action, s};
    if let Some(out) = cx.local.remove("look.pack.export") {
        let ok = out["ok"] == true;
        cx.local_set("look.pack.status", if ok { String::new() } else { s(&out["error"]) });
        cx.local_set("look.pack.savedTo", if ok { s(&out["file"]) } else { String::new() });
    }
    if let Some(out) = cx.local.remove("look.pack.inspect") {
        let ok = out["ok"] == true;
        cx.local_set("look.pack.status", if ok { String::new() } else { s(&out["error"]) });
        let file = cx.local_s("look.pack.choosing");
        cx.local_set("look.pack.pending", if ok { json!({"file": file, "info": out}) } else { Value::Null });
    }
    // (the author's key, checked against the signature: the look stays
    // pending either way)
    if let Some(out) = cx.local.remove("look.pack.checkKey") {
        if out["ok"] == true && out["signature"]["verified"] == true {
            cx.local_set("look.pack.status", String::new());
            let key = cx.local_s("look.pack.keyChoosing");
            if let Some(p) = cx.local.get_mut("look.pack.pending").filter(|p| p.is_object()) {
                p["info"] = out;
                p["key"] = Value::from(key);
            }
        } else {
            cx.local_set("look.pack.status", s(&out["error"]));
            if out["signature"]["state"] == "bad" {
                cx.local_set("look.pack.pending", Value::Null);
            }
        }
    }
    if let Some(out) = cx.local.remove("look.authors.remove") {
        if out["ok"] == true {
            cx.toast("Removed from trusted authors", None);
        } else {
            cx.local_set("look.pack.status", s(&out["error"]));
        }
        cx.local.remove("look.authors"); // (read again)
    }
    if let Some(out) = cx.local.remove("look.pack.import") {
        if out["signature"]["state"] == "trusted" {
            cx.local.remove("look.authors"); // (one may have been added)
        }
        if out["ok"] != true {
            cx.local_set("look.pack.status", s(&out["error"]));
            return;
        }
        cx.local_set("look.pack.status", String::new());
        let undo_file = s(&out["undo"]);
        let undo: Action = action(move |cx, _| {
            let f = undo_file.clone();
            cx.spawn("look.pack.undo", move || helper(vec!["restore".into(), f, "--config".into(), config_dir(), "--no-undo".into()]));
        });
        cx.toast(format!("“{}” applied", s(&out["name"])), Some(undo));
        let look = s(&out["look"]);
        let now = if cx.material { "material" } else { "glass" };
        if look != now {
            follow(cx, &look); // (the other look: the shell restarts in it)
        } else if out["iconTheme"] == true {
            cx.ask("look", "repairShell", Value::Null);
        }
    }
    if let Some(back) = cx.local.remove("look.pack.undo") {
        if back["ok"] == true {
            cx.toast("Your look from before is back", None);
            follow(cx, &s(&back["look"]));
        } else {
            cx.local_set("look.pack.status", s(&back["error"]));
        }
    }
}

fn share(cx: &mut Ctx, p: &mut Page) {
    use super::super::about::about::{config_dir, helper};
    use super::super::about::{s, tilde};
    let status = cx.local_s("look.pack.status");
    let saved = cx.local_s("look.pack.savedTo");
    let saving = cx.local_b("look.pack.export.busy");
    let reading = cx.local_b("look.pack.inspect.busy");
    let applying = cx.local_b("look.pack.import.busy") || cx.local_b("look.pack.undo.busy");
    let name = cx.local_s("look.pack.name");
    let set_name = cx.on(|cx, a| {
        if a.i == 1 {
            cx.local_set("look.pack.name", a.s.trim().to_string());
        }
    });
    let n2 = name.clone();
    let go = cx.on(move |cx, a| {
        if a.i == 1 {
            let (dir, name) = (a.s.clone(), n2.clone());
            cx.local_set("look.pack.status", "Saving…");
            cx.local_set("look.pack.savedTo", "");
            cx.spawn("look.pack.export", move || helper(vec!["export".into(), dir, "--config".into(), config_dir(), "--look-only".into(), "--name".into(), name]));
        } else {
            cx.choose_file(&a.id, true, "Choose where to save the look", "~/Documents", "");
        }
    });
    let show = {
        let folder = saved.rsplit_once('/').map_or("/".to_string(), |x| if x.0.is_empty() { "/".to_string() } else { x.0.to_string() });
        cx.on(move |cx, _| cx.ask("about", "openFile", json!([folder])))
    };
    let open = cx.on(|cx, a| {
        if a.i == 1 {
            let f = a.s.clone();
            cx.local_set("look.pack.pending", Value::Null);
            cx.local_set("look.pack.choosing", f.clone());
            cx.local_set("look.pack.status", "Reading…");
            cx.spawn("look.pack.inspect", move || helper(vec!["inspect".into(), f, "--config".into(), config_dir()]));
        } else {
            cx.choose_file(&a.id, false, "Choose a look", "~/Downloads", "Tessera looks|*.tessera-look");
        }
    });
    let g = p.group("Share a look");
    g.footer(if status.is_empty() {
        "A look file has your look, accent, glass, icons, lock screen clock, dock size and wallpaper; nothing else. Applying one keeps your look for Undo.".to_string()
    } else {
        status
    });
    g.row(Row::new("Name").detail("What the look is called when you share it").field(name, format!("Tessera look {}", crate::util::now("%Y-%m-%d")), set_name).width(220.0));
    g.row(Row::new("Share this look").detail("Saves a .tessera-look file in a folder you choose").buttons(vec![btn(if saving { "Saving…" } else { "Share…" }).on(saving).off(saving)], go));
    g.row(Row::new("Saved").visible(!saved.is_empty()).detail(tilde(&saved)).button("Show in Files", show));
    g.row(Row::new("Apply a look").detail("A .tessera-look file someone shared").buttons(vec![btn(if reading { "Reading…" } else { "Choose…" }).on(reading).off(reading || applying)], open));
    let pending = cx.local.get("look.pack.pending").cloned().unwrap_or(Value::Null);
    if !pending.is_null() {
        let f = s(&pending["file"]);
        let sig = pending["info"]["signature"].clone();
        let author = s(&pending["info"]["author"]);
        let choices = apply_choices(&sig);
        let checking = cx.local_b("look.pack.checkKey.busy");
        let (key, f2, a2) = (s(&pending["key"]), f.clone(), author.clone());
        // (the author's public key, chosen: the signature is checked with it
        // before anything is trusted; its own action, so a chosen file is
        // never taken for one of the buttons)
        let pick_key = cx.on(move |cx, a| {
            if a.i == 1 && !a.s.is_empty() {
                let (f, k) = (f.clone(), a.s.clone());
                cx.local_set("look.pack.keyChoosing", k.clone());
                cx.spawn("look.pack.checkKey", move || helper(vec!["inspect".into(), f, "--config".into(), config_dir(), "--key".into(), k]));
            }
        });
        let decide = cx.on(move |cx, a| {
            let choice = choices.get(a.i.max(0) as usize).copied().unwrap_or("Cancel");
            if choice == "Trust…" {
                cx.choose_file(&pick_key, false, "Choose the author's public key", "~/Downloads", "minisign public keys|*.pub");
                return;
            }
            cx.local_set("look.pack.pending", Value::Null);
            let mut args = vec!["import".to_string(), f2.clone(), "--config".into(), config_dir()];
            match choice {
                "Apply" => {}
                "Apply anyway" => args.push("--anyway".into()),
                "Trust and apply" => args.extend(["--trust-key".to_string(), key.clone(), "--trust-name".into(), a2.clone()]),
                _ => return,
            }
            cx.local_set("look.pack.status", "Applying…");
            cx.spawn("look.pack.import", move || helper(args));
        });
        let title = s(&pending["info"]["name"]);
        let (sig_title, sig_detail) = signature_words(&sig, &author);
        let n = apply_choices(&sig).len();
        let buttons = apply_choices(&sig)
            .into_iter()
            .enumerate()
            .map(|(i, c)| {
                let b = btn(if c == "Trust…" && checking { "Checking…" } else { c });
                if i + 1 == n { b.primary().off(applying || checking) } else { b }
            })
            .collect();
        let trusted = sig["state"] == "trusted";
        p.group("")
            .row(Row::new(if title.is_empty() { "Apply this look?".to_string() } else { format!("Apply “{title}”?") })
                .detail(describe_look(&pending["info"], cx.clock24()))
                .buttons(buttons, decide))
            .row(Row::new(sig_title).icon(if trusted { "shield-check" } else { "warning" }).detail(sig_detail));
    }
    authors(cx, p);
}

/// Trusted authors: whose signed looks apply without asking (the keyring;
/// Tessera's own key first, never removable)
fn authors(cx: &mut Ctx, p: &mut Page) {
    use super::super::about::about::{config_dir, helper};
    use super::super::about::s;
    let list = cx.once("look.authors", || helper(vec!["authors".into(), "list".into(), "--config".into(), config_dir()]));
    let Some(all) = list["authors"].as_array().cloned() else { return };
    let removing = cx.local_b("look.authors.remove.busy");
    let g = p.group("Trusted authors");
    g.footer("Looks signed by these authors apply without asking. Tessera's own key can't be removed.");
    for a in all {
        let id = s(&a["key_id"]);
        let mut r = Row::new(s(&a["name"])).detail(if a["builtin"] == true { format!("Tessera's own key · {id}") } else { format!("Key {id}") });
        if a["builtin"] != true {
            let act = cx.on(move |cx, _| {
                let id = id.clone();
                cx.spawn("look.authors.remove", move || helper(vec!["authors".into(), "untrust".into(), id, "--config".into(), config_dir()]));
            });
            r = r.buttons(vec![btn("Remove").danger().off(removing)], act);
        }
        g.row(r);
    }
}

/// The custom material's and the optics' sliders: (key, label, hint, from, to)
const ADVANCED: [(&str, &str, &str, f32, f32); 7] = [
    ("glassLens", "Glass", "How much it bends what's behind", 0.0, 1.0),
    ("glassBlur", "Frost", "How much it blurs what's behind, in pixels", 4.0, 12.0),
    ("glassSolid", "Solid", "How opaque it is", 0.0, 1.0),
    ("glassTint", "Tint", "", 0.0, 2.0),
    ("glassIor", "Index of refraction", "How strongly the edge bends what's behind; glass is about 1.5", 1.0, 2.0),
    ("glassRefraction", "Refraction", "How far in from the edge the bending reaches", 0.4, 2.0),
    ("glassDispersion", "Dispersion", "Colour fringes at the edge, like a prism", 0.0, 1.0),
];

/// A slider's reading in the Advanced panel ("75%", "1.50", "None")
pub fn advanced_value(key: &str, v: f32) -> String {
    if key == "glassIor" {
        format!("{v:.2}")
    } else if key == "glassBlur" {
        format!("{} px", v.round())
    } else if key == "glassDispersion" && v < 0.005 {
        "None".into()
    } else {
        format!("{}%", (v * 100.0).round())
    }
}

/// The icon style drawn: the look's own ("look") is Themed in Material and
/// Clear in Glass
pub fn effective_icon_style(style: &str, material: bool) -> &str {
    if style == "look" {
        if material { "themed" } else { "clear" }
    } else {
        style
    }
}

pub fn glass(cx: &mut Ctx, p: &mut Page) {
    p.title = if cx.material { "Match apps".into() } else { "Glass".into() };
    super::glassplugin::top(cx, p);
    // (what the row above doesn't cover: a current plugin whose pointer hook
    // didn't take; Health's row for it, with its steps)
    let loaded = feed(cx)["glassPlugin"].as_bool().unwrap_or(cx.shell.plugin);
    if !cx.material && loaded && super::glassplugin::current(cx).is_none() {
        super::super::about::health::problems(cx, p, &["plugin"], "appearance/glass");
    }

    // Material has no glass, so this page keeps only Match apps, and says why
    if cx.material {
        let show = cx.on(|cx, _| cx.go("appearance", ""));
        p.group("").row(Row::new("Glass belongs to the Glass look")
            .icon("info")
            .detail("Material's surfaces are solid colours from your wallpaper, so there's no glass to tune. Your glass settings are kept for when you switch back.")
            .button("Show looks", show));
    }

    let gm = super::super::glass_material(cx);
    let [lens, _frost, solid, _tint] = amounts(cx);
    let tier = super::super::glass_tier(cx);
    let advanced = cx.local_b("look.glassAdvanced");
    if !cx.material {
        let custom = gm == "custom";
        let values = ["liquid", "frosted", "solid", "custom"];
        let options: Vec<&str> = if custom { vec!["Glass", "Frost", "Solid", "Custom"] } else { vec!["Glass", "Frost", "Solid"] };
        let mat = cx.on(move |cx, a| {
            if a.i == 100 {
                // The three amounts behind the presets, as sliders; starting
                // from whatever is showing, so they don't jump
                let open = !cx.local_b("look.glassAdvanced");
                if open {
                    let a = amounts(cx);
                    cx.set_num("appearance.glassLens", a[0] as f64);
                    cx.set_num("appearance.glassFrost", a[1] as f64);
                    cx.set_num("appearance.glassBlur", cx.f("appearance.glassBlur").clamp(4.0, 12.0) as f64);
                    cx.set_num("appearance.glassSolid", a[2] as f64);
                    cx.set_num("appearance.glassTint", a[3] as f64);
                }
                cx.local_set("look.glassAdvanced", open);
            } else if let Some(v) = values.get(a.i.max(0) as usize) {
                cx.set("appearance.glass", *v);
                // (it holds the glass solid: choosing another ends it, as
                // Material's Transparency does)
                if *v != "solid" {
                    cx.set("appearance.reduceTransparency", false);
                }
            }
        });
        let mut material = Row::new("Material").ctl("look", "glass-material", mat).width(if custom { 300.0 } else { 230.0 });
        material.opts = options.iter().map(|o| Opt::new(*o)).collect();
        material.index = idx(&values, &gm);
        material.on = advanced;
        // (without the plugin, the row at the top says so and builds it)
        let footer = match gm.as_str() {
            "liquid" => "Glass bends whatever is behind it, live, with light catching the edges.",
            "frosted" => "Frost (the default) blurs what's behind, with a thin lens at the edges: light on the GPU. Glass is the full engine, bending what's behind it live.",
            "solid" if cx.b("appearance.reduceTransparency") => "Solid: Reduce transparency is on. Choosing Glass or Frost turns it off.",
            "solid" => "Solid turns transparency off, everywhere.",
            _ => "Your own mix of lens, frost and solid. Advanced… changes it.",
        };
        let motion = cx.s("appearance.motion");
        let mv = ["subtle", "snappy", "expressive"];
        let mp = cx.pick("appearance.motion", &mv);
        let radius = cx.i("appearance.windowRadius");
        let rn = cx.num("appearance.windowRadius", 1.0);
        let corners = cx.b("appearance.screenCorners");
        let ct = cx.toggle("appearance.screenCorners");
        p.group("Glass")
            .footer(footer)
            .row(material)
            .row(Row::new("Motion")
                .detail(match motion.as_str() {
                    "expressive" => "More pull toward the pointer and bouncier springs",
                    "snappy" => "Quick springs that settle at once, with little pull: the quickest feel",
                    _ => "Springs with a touch of overshoot",
                })
                .segmented(&["Subtle", "Snappy", "Expressive"], idx(&mv, &motion), mp)
                .width(300.0))
            .row(Row::new("Window corners").detail(format!("{radius} px, continuous curve")).slider(radius as f32, 0.0, 32.0, 1.0, rn).width(220.0))
            .row(Row::new("Rounded screen corners").switch(corners, ct));

        // Advanced…: the custom material and the optics, in a popover by
        // its button (the QML's QQC.Popup)
        if advanced {
            let dark = cx.dark;
            let data: Vec<Opt> = ADVANCED
                .iter()
                .enumerate()
                .map(|(i, (key, label, hint, _, _))| {
                    // (each slider's range: settings-look.slint's by `style`, ADVANCED's)
                    let v = if *key == "glassBlur" { cx.f("appearance.glassBlur").clamp(4.0, 12.0) } else { cx.f(&format!("appearance.{key}")) };
                    let hint = if *key == "glassTint" { if dark { "How much it darkens what's behind" } else { "How milky it is" } } else { hint };
                    Opt::new(*label).detail(hint).num(v).style(i as i32).id(advanced_value(key, v))
                })
                .collect();
            let act = cx.on(|cx, a| {
                if a.i == 200 {
                    // Reset to Glass
                    cx.set("appearance.glass", "liquid");
                    cx.set("appearance.reduceTransparency", false);
                    cx.set_num("appearance.glassIor", 1.5);
                    cx.set_num("appearance.glassRefraction", 1.0);
                    cx.set_num("appearance.glassDispersion", 0.35);
                    cx.set_num("appearance.glassLens", 1.0);
                    cx.set_num("appearance.glassFrost", 0.75);
                    cx.set_num("appearance.glassBlur", 6.0);
                    cx.set_num("appearance.glassSolid", 0.0);
                    cx.set_num("appearance.glassTint", 0.75);
                    return;
                }
                let Some((key, ..)) = ADVANCED.get(a.i.max(0) as usize) else { return };
                // (the frost in whole pixels)
                let v = if *key == "glassBlur" { (a.f as f64).round().clamp(4.0, 12.0) } else { (a.f as f64 * 100.0).round() / 100.0 };
                cx.set_num(&format!("appearance.{key}"), v);
                // (the amounts make it Custom; the frost and the optics apply
                // to any material)
                if a.i < 4 && *key != "glassBlur" {
                    cx.set("appearance.glass", "custom");
                    cx.set("appearance.reduceTransparency", false);
                }
            });
            let b = p.custom("look", "glass-advanced");
            // (the QML's QQC.Popup: a popover by the Advanced… button)
            b.data(data).id(act).text("look.glassAdvanced").popover();
            b.num = lens.max(0.15);
        }
    }

    // Match apps
    let available = cx.material || feed(cx)["appThemeAvailable"].as_bool().unwrap_or_else(|| crate::pages::accounts::defaultapps::on_path("matugen"));
    let at = cx.s("appearance.appTheme");
    let av = ["off", "accent", "wallpaper"];
    let ap = cx.pick("appearance.appTheme", &av);
    let footer = if !available {
        "Install matugen to colour your apps to match.".to_string()
    } else if at == "off" {
        "Apps keep their own colours.".to_string()
    } else {
        format!(
            "Apps get colours from your {}, light or dark with Tessera. Open apps update when they can; others on their next start. Turning this off removes the colours again.",
            if at == "wallpaper" { "wallpaper" } else { "accent colour" }
        )
    };
    let mut rows = vec![Row::new("Colours from").segmented(&["Off", "Accent", "Wallpaper"], idx(&av, &at), ap).enabled(available).width(260.0)];
    if at != "off" {
        let targets = cx.list("appearance.appThemeTargets");
        for (id, label) in [("gtk", "GTK apps"), ("qt", "Qt and KDE apps"), ("terminals", "Terminals (foot, kitty, Alacritty)"), ("browsers", "Firefox (with Pywalfox) and Chromium")] {
            let on = targets.iter().any(|t| t == id);
            let t = cx.on(move |cx, _| {
                let cur = cx.list("appearance.appThemeTargets");
                let mut next: Vec<Value> = cur.iter().filter(|x| *x != id).map(|x| Value::from(x.clone())).collect();
                if !cur.iter().any(|x| x == id) {
                    next.push(Value::from(id));
                }
                cx.set("appearance.appThemeTargets", Value::Array(next));
            });
            rows.push(Row::new(label).switch(on, t));
        }
    }
    let g = p.group("Match apps");
    g.footer(footer);
    for r in rows {
        g.row(r);
    }

    // ── More options ──
    p.more(cx);
    {
        let depth = cx.s("appearance.glassDepth");
        let dv = ["thin", "depth", "auto"];
        let dp = cx.pick("appearance.glassDepth", &dv);
        // (says what the row at the top says, with its buttons)
        let glass_row = super::glassplugin::compositor_row(cx).visible(tier != "solid");
        let tint = cx.b("appearance.wallpaperTint");
        let tt = cx.toggle("appearance.wallpaperTint");
        p.group("Glass")
            .row(Row::new("Lens").visible(lens > 0.4 && solid < 0.9).segmented(&["Thin", "Depth", "Auto"], idx(&dv, &depth), dp).width(260.0))
            .row(glass_row)
            .row(Row::new("Tint glass with wallpaper colour").switch(tint, tt));
    }
    p.end_more();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn times_as_the_shell_writes_them() {
        assert_eq!(hm(390, false), "6:30 AM");
        assert_eq!(hm(1110, false), "6:30 PM");
        assert_eq!(hm(0, false), "12:00 AM");
        assert_eq!(hm(390, true), "06:30");
    }

    #[test]
    fn advanced_readings() {
        assert_eq!(advanced_value("glassIor", 1.5), "1.50");
        assert_eq!(advanced_value("glassDispersion", 0.0), "None");
        assert_eq!(advanced_value("glassTint", 0.75), "75%");
        assert_eq!(advanced_value("glassBlur", 6.2), "6 px");
        assert_eq!(effective_icon_style("look", false), "clear");
        assert_eq!(effective_icon_style("look", true), "themed");
        assert_eq!(effective_icon_style("tinted", false), "tinted");
    }

    #[test]
    fn a_look_file_described() {
        let i = json!({"name": "Pink glass", "author": "Sam", "look": "glass", "accent": "pink", "settings": 12, "pictures": 1, "created": "2026-12-09T10:05:00"});
        assert_eq!(describe_look(&i, false), "By Sam · Glass look · pink accent · 12 settings · a wallpaper. Made 9 Dec 2026, 10:05 AM.");
        assert_eq!(describe_look(&json!({"settings": 1}), false), "1 setting.");
    }

    #[test]
    fn a_looks_signature_in_words_and_its_buttons() {
        let trusted = json!({"state": "trusted", "name": "Sam", "key_id": "0011223344556677"});
        assert_eq!(signature_words(&trusted, "Sam").0, "Signed by Sam");
        assert_eq!(apply_choices(&trusted), ["Cancel", "Apply"]);
        let unknown = json!({"state": "unknown", "key_id": "0011223344556677", "verified": false});
        assert_eq!(signature_words(&unknown, "Sam").0, "Signed by an unknown author (key 0011223344556677)");
        assert_eq!(apply_choices(&unknown), ["Cancel", "Apply anyway", "Trust…"]);
        let checked = json!({"state": "unknown", "key_id": "0011223344556677", "verified": true});
        assert_eq!(signature_words(&checked, "").0, "Trust this author?");
        assert!(signature_words(&checked, "Sam").1.contains("0011223344556677"));
        assert_eq!(apply_choices(&checked), ["Cancel", "Apply anyway", "Trust and apply"]);
        let unsigned = json!({"state": "unsigned"});
        assert_eq!(signature_words(&unsigned, "").0, "Not signed");
        assert_eq!(apply_choices(&unsigned), ["Cancel", "Apply anyway"]);
        // (nothing at all, as from an older helper: no plain Apply)
        assert_eq!(apply_choices(&Value::Null), ["Cancel", "Apply anyway"]);
    }

    #[test]
    fn the_menu_icons_are_the_look_packs() {
        // (settings-backup.py's MENU_ICONS: a shared look's menu icon is one of these)
        let py = include_str!("../../../../../../../shell/assets/scripts/settings-backup.py");
        for (v, _, _) in MENU_ICONS {
            assert!(py.contains(&format!("\"{v}\"")), "{v}");
        }
    }

    #[test]
    fn eighteen_menu_icons() {
        assert_eq!(MENU_ICONS.len(), 18);
        assert_eq!(MENU_ICONS[0].0, "tessera");
    }
}
