//! What the QML shell tells the Control Center (stdin lines
//! `{"to":"controlcenter", …}` from shell/modules/controlcenter/RustBridge.qml),
//! and the pages built here from the sound server. Most modules' state lives
//! in the shell's own services (Focus, Sharing, Night Light, Caffeine,
//! Bluetooth, the Wi-Fi networks, the media player…) until those move to Rust:
//! the shell sends what each says (label, icon, on, status, usable) and the
//! open page's rows as plain blocks, and does what a click asks
//! (`shell::ask("cc.act" | "cc.block" | "cc.pick" …)`). The sliders, the Sound
//! and Microphone pages, the battery and Wi-Fi's own status are read here
//! (services::audio, brightness, status).
//!
//!   {"to":"controlcenter","state":{"modules":{id:{…}},"media":{…},"cast":…,"avatar":…}}
//!   {"to":"controlcenter","page":{"name":"wifi","title":"Wi-Fi","switch":true,…,"blocks":[…]}}
//!   {"to":"controlcenter","ccPage":"focus"}      the page Panels.ccPage asks for
//!   {"to":"controlcenter","editing":true}        Panels.ccEditing

use crate::services::appmix;
use crate::services::audio::{self, Sound};
use serde_json::Value;
use std::collections::HashMap;

fn s(v: &Value, k: &str) -> String {
    v[k].as_str().unwrap_or("").to_string()
}
fn b(v: &Value, k: &str) -> bool {
    v[k].as_bool().unwrap_or(false)
}
fn f(v: &Value, k: &str) -> f64 {
    v[k].as_f64().unwrap_or(0.0)
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct MenuItem {
    pub text: String,
    pub checked: bool,
    pub separator: bool,
    pub danger: bool,
}

pub fn menu(v: &Value) -> Vec<MenuItem> {
    v.as_array().map(|a| a.iter().map(|m| MenuItem { text: s(m, "text"), checked: b(m, "checked"), separator: b(m, "sep"), danger: b(m, "danger") }).collect()).unwrap_or_default()
}

/// One module as the shell has it now
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Module {
    pub label: String,
    pub icon: String,
    pub on: bool,
    pub status: String,
    pub usable: bool,
    /// why it can't be used here ("" when it can)
    pub why: String,
    /// info tiles: the reading and what it means (CPU & Memory, Weather)
    pub title: String,
    pub sub: String,
    pub menu: Vec<MenuItem>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Media {
    pub has: bool,
    pub identity: String,
    pub title: String,
    pub artist: String,
    pub playing: bool,
    /// a local picture of the album art ("" none)
    pub art: String,
    pub can_prev: bool,
    pub can_next: bool,
    pub can_toggle: bool,
    pub can_seek: bool,
    /// seconds
    pub position: f64,
    pub length: f64,
}

/// Everything the shell says about the panel's modules
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Said {
    /// the shell has looked at everything that decides what can be used
    /// (just after a start it hasn't: known.rs)
    pub sure: bool,
    pub modules: HashMap<String, Module>,
    pub media: Media,
    /// a TV to cast to (or casting)
    pub cast: bool,
    pub casting: bool,
    pub cast_tip: String,
    /// your picture (a file) and name
    pub avatar: String,
    pub user: String,
    /// Sound's outputs that switch the sound card over first (AudioProfiles:
    /// a monitor's speakers while the laptop's are on): name, kind, switching
    pub profiles: Vec<Profile>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Profile {
    pub name: String,
    /// display | headphones | (speakers)
    pub kind: String,
    pub busy: bool,
    /// its card and profile, for the pick (the host's audio_profiles::alt_id)
    pub id: String,
}

impl Said {
    pub fn from(v: &Value) -> Self {
        let modules = v["modules"]
            .as_object()
            .map(|o| {
                o.iter()
                    .map(|(k, m)| {
                        let usable = m["usable"].as_bool().unwrap_or(true);
                        (k.clone(), Module { label: s(m, "label"), icon: s(m, "icon"), on: b(m, "on"), status: s(m, "status"), usable, why: s(m, "why"), title: s(m, "title"), sub: s(m, "sub"), menu: menu(&m["menu"]) })
                    })
                    .collect()
            })
            .unwrap_or_default();
        let m = &v["media"];
        let media = Media {
            has: b(m, "has"),
            identity: s(m, "identity"),
            title: s(m, "title"),
            artist: s(m, "artist"),
            playing: b(m, "playing"),
            art: s(m, "art").trim_start_matches("file://").to_string(),
            can_prev: b(m, "prev"),
            can_next: b(m, "next"),
            can_toggle: b(m, "toggle"),
            can_seek: b(m, "seek"),
            position: f(m, "position"),
            length: f(m, "length"),
        };
        let profiles = v["profiles"].as_array().map(|a| a.iter().map(|p| Profile { name: s(p, "name"), kind: s(p, "kind"), busy: b(p, "busy"), id: s(p, "id") }).collect()).unwrap_or_default();
        // (one that doesn't say: the QML shell, which answers when it knows)
        let sure = v.is_object() && v["sure"].as_bool().unwrap_or(true);
        Self { sure, modules, media, cast: b(v, "cast"), casting: b(v, "casting"), cast_tip: s(v, "castTip"), avatar: s(v, "avatar").trim_start_matches("file://").to_string(), user: s(v, "user"), profiles }
    }

    /// Whether this computer can use it (until the shell says: yes)
    pub fn usable(&self, id: &str) -> bool {
        self.modules.get(id).is_none_or(|m| m.usable)
    }
}

// ── Pages ────────────────────────────────────────────────────────────────

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum BlockKind {
    /// a section heading (Output, Applications…)
    Head,
    /// a list row (ListRow.qml)
    #[default]
    Row,
    /// a line of text (a hint, why it's empty, an error)
    Note,
    /// a segmented control
    Seg,
    /// a slider (an app's volume, the microphone's)
    Slider,
    /// a password field with Join (a Wi-Fi network)
    Pass,
    /// why something doesn't work, and its fix (ServiceNotice.qml)
    Notice,
    /// an app playing sound: its icon (mutes), its name
    App,
    /// room
    Gap,
    /// a text field (Sharing's name): its text in `title`, placeholder in
    /// `status`; `flag`: a secret (masked)
    Field,
    /// a reading and its last minute (ResourcesPage): `graph` the line
    Graph,
    /// a picture on white (WifiShareCard's QR code): `picture`
    Picture,
    /// buttons in a row (`options`), `current` the primary one
    Buttons,
}

impl BlockKind {
    pub fn code(self) -> i32 {
        self as i32
    }
    fn named(t: &str) -> Option<Self> {
        Some(match t {
            "head" => Self::Head,
            "row" => Self::Row,
            "note" => Self::Note,
            "seg" => Self::Seg,
            "slider" => Self::Slider,
            "pass" => Self::Pass,
            "notice" => Self::Notice,
            "app" => Self::App,
            "gap" => Self::Gap,
            "field" => Self::Field,
            "graph" => Self::Graph,
            "picture" => Self::Picture,
            "buttons" => Self::Buttons,
            _ => return None,
        })
    }
}

/// Notes' colours
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Tone {
    #[default]
    Secondary,
    Tertiary,
    Danger,
}

impl Tone {
    pub fn code(self) -> i32 {
        self as i32
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Block {
    pub kind: BlockKind,
    pub id: String,
    pub icon: String,
    /// a device's picture (a file)
    pub picture: String,
    pub title: String,
    pub status: String,
    pub highlighted: bool,
    pub trailing: String,
    pub busy: bool,
    /// a small button of its own (Share this network)
    pub action: String,
    pub disabled: bool,
    pub value: f64,
    pub tone: Tone,
    pub center: bool,
    pub options: Vec<String>,
    pub current: i32,
    pub menu: Vec<MenuItem>,
    /// a muted app; a password long enough
    pub flag: bool,
    /// Gap: its height; Head: room above (1 small, 2 more)
    pub height: f32,
    /// Graph: its readings, 0..1 (graph_paths draws them)
    pub graph: Vec<f32>,
}

/// A graph's readings (the last 60, oldest first) as levels 0..1 of `max`
/// (0: of the largest reading)
fn graph_levels(values: &[f64], max: f64) -> Vec<f32> {
    let v = &values[values.len().saturating_sub(60)..];
    let top = if max > 0.0 { max } else { v.iter().cloned().fold(0.0, f64::max).max(1e-9) };
    v.iter().map(|x| (x / top).clamp(0.0, 1.0) as f32).collect()
}

/// A graph's height as drawn (controlcenter.slint's Block, kind 10)
const GRAPH_H: f32 = 46.0;

/// A graph's line and the area under it as Path commands in a `width` × 46
/// box, its size on screen: a Path keeps its box's shape, so a 60 × 100 one
/// drew the minute as a sliver in the middle. A minute fills the width; fewer
/// readings start further right.
pub fn graph_paths(levels: &[f32], width: f32) -> (String, String) {
    if levels.len() < 2 {
        return Default::default();
    }
    let step = width / 59.0;
    let x0 = width - (levels.len() - 1) as f32 * step;
    let mut line = String::new();
    for (i, l) in levels.iter().enumerate() {
        let y = GRAPH_H - 1.0 - l * (GRAPH_H - 2.0);
        line.push_str(&format!("{} {:.1} {:.1} ", if i == 0 { "M" } else { "L" }, x0 + i as f32 * step, y));
    }
    let line = line.trim_end().to_string();
    let fill = format!("{line} L {width:.1} {GRAPH_H:.1} L {x0:.1} {GRAPH_H:.1} Z");
    (line, fill)
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Page {
    pub name: String,
    pub title: String,
    pub switch: bool,
    pub switch_on: bool,
    pub switch_label: String,
    pub refresh: bool,
    pub blocks: Vec<Block>,
}

impl Page {
    pub fn from(v: &Value) -> Self {
        let blocks = v["blocks"]
            .as_array()
            .map(|a| {
                a.iter()
                    .filter_map(|x| {
                        let kind = BlockKind::named(x["t"].as_str()?)?;
                        Some(Block {
                            kind,
                            id: s(x, "id"),
                            icon: s(x, "icon"),
                            picture: s(x, "pic").trim_start_matches("file://").to_string(),
                            title: if kind == BlockKind::Head || kind == BlockKind::Note { s(x, "text") } else { s(x, "title") },
                            status: s(x, "status"),
                            highlighted: b(x, "hl"),
                            trailing: s(x, "trail"),
                            busy: b(x, "busy"),
                            action: s(x, "act"),
                            disabled: b(x, "dis"),
                            value: f(x, "value"),
                            tone: match x["tone"].as_str() {
                                Some("tertiary") => Tone::Tertiary,
                                Some("danger") => Tone::Danger,
                                _ => Tone::Secondary,
                            },
                            center: b(x, "center"),
                            options: x["options"].as_array().map(|o| o.iter().filter_map(|v| v.as_str().map(str::to_string)).collect()).unwrap_or_default(),
                            current: x["cur"].as_i64().unwrap_or(0) as i32,
                            menu: menu(&x["menu"]),
                            flag: b(x, "flag"),
                            height: x["h"].as_f64().unwrap_or(if kind == BlockKind::Gap { 8.0 } else { 0.0 }) as f32,
                            graph: x["values"].as_array().map(|a| graph_levels(&a.iter().filter_map(Value::as_f64).collect::<Vec<_>>(), x["max"].as_f64().unwrap_or(1.0))).unwrap_or_default(),
                        })
                    })
                    .collect()
            })
            .unwrap_or_default();
        let title = s(v, "title");
        Self {
            name: s(v, "name"),
            switch_label: v["switchLabel"].as_str().map_or_else(|| format!("Use {title}"), str::to_string),
            title,
            switch: b(v, "switch"),
            switch_on: b(v, "switchOn"),
            refresh: b(v, "refresh"),
            blocks,
        }
    }
}

/// Material's segmented lists: rows that follow one another are one group,
/// its ends round (ListRow's roundTop / roundBottom): (first, last) per block
pub fn groups(blocks: &[Block]) -> Vec<(bool, bool)> {
    let row = |i: usize| blocks.get(i).is_some_and(|b| b.kind == BlockKind::Row);
    (0..blocks.len()).map(|i| (i == 0 || !row(i - 1), !row(i + 1))).collect()
}

fn head(text: &str, above: f32) -> Block {
    Block { kind: BlockKind::Head, title: text.into(), height: above, ..Default::default() }
}

/// AudioStreams.outputIcon / inputIcon, from what the device is called
pub fn device_icon(d: &audio::Device, input: bool) -> &'static str {
    let n = format!("{} {}", d.name, d.description).to_lowercase();
    if d.bluetooth || n.contains("headset") || n.contains("headphone") {
        "headphones"
    } else if n.contains("hdmi") || n.contains("displayport") {
        "monitor"
    } else if input && n.contains("webcam") {
        "webcam"
    } else if input {
        "microphone"
    } else if n.contains("usb") {
        "speaker-hifi"
    } else {
        "laptop"
    }
}

/// The drawing of a sound device (AudioStreams.picture: Bluetooth audio by
/// its name, the computer's own, none for screens and USB), a file in
/// shell/assets/devices
pub fn device_picture(d: &audio::Device) -> String {
    let n = format!("{} {}", audio::list_name(d), d.name).to_lowercase();
    let kind = if d.bluetooth || n.contains("bluez") {
        let name = audio::list_name(d).to_lowercase();
        if name.contains("soundbar") || name.contains("sound bar") {
            "soundbar"
        } else if ["buds", "pods", "earbud", "earphone", " tws", "wf-", "liberty", "freeclip"].iter().any(|k| name.contains(k)) {
            "earbuds"
        } else {
            "headphones"
        }
    } else if ["hdmi", "displayport", "usb", "webcam", "camera"].iter().any(|k| n.contains(k)) {
        return String::new();
    } else if has_battery() {
        "laptop"
    } else {
        // (a desktop's own jacks: not a laptop drawing; the row's icon shows)
        return String::new();
    };
    crate::util::asset(&format!("shell/assets/devices/{kind}.svg")).map(|p| p.to_string_lossy().into_owned()).unwrap_or_default()
}

/// A battery of the computer's own, of any name (CMB0, macsmc-battery: not
/// only BAT0): a laptop (read once)
fn has_battery() -> bool {
    static B: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *B.get_or_init(|| {
        use tessera_core::power_supply::{read, CLASS};
        read(std::path::Path::new(CLASS)).iter().any(|s| s.system_battery())
    })
}

/// How wide a character draws, in average characters: CJK, Hangul, kana,
/// full-width forms and emoji take about two
fn char_weight(c: char) -> f32 {
    let u = c as u32;
    let wide = (0x1100..=0x115F).contains(&u)
        || (0x2E80..=0xA4CF).contains(&u)
        || (0xAC00..=0xD7A3).contains(&u)
        || (0xF900..=0xFAFF).contains(&u)
        || (0xFE30..=0xFE4F).contains(&u)
        || (0xFF00..=0xFF60).contains(&u)
        || (0xFFE0..=0xFFE6).contains(&u)
        || (0x1F300..=0x1FAFF).contains(&u)
        || (0x20000..=0x3FFFD).contains(&u);
    if wide { 2.0 } else { 1.0 }
}

/// How tall a wrapped line of text gets (Slint measures wrapped text in a
/// layout as one line): its lines at `font` px in `width`, about half an em
/// a character (wide scripts twice that), with a tenth of each line lost to
/// word wrapping once a paragraph wraps at all
pub fn text_height(text: &str, font: f32, width: f32) -> f32 {
    if text.is_empty() {
        return 0.0;
    }
    let per_line = (width / (font * 0.52)).max(1.0);
    let mut lines = 0.0f32;
    for para in text.split('\n') {
        let w: f32 = para.chars().map(char_weight).sum();
        let n = if w <= per_line { 1.0 } else { (w / (per_line * 0.9)).ceil() };
        lines += n.max(1.0);
    }
    (lines * (font * 1.3).round()).ceil()
}

/// The microphone part (MicSection.qml): its level, then the inputs
fn mic_blocks(snd: &Sound, out: &mut Vec<Block>, title: bool) {
    if title {
        out.push(head("Microphone", 1.0));
    }
    if snd.sources.is_empty() {
        out.push(Block { kind: BlockKind::Note, title: "No microphone found. Connect one, or check that it's turned on.".into(), center: true, ..Default::default() });
        return;
    }
    let muted = snd.mic_muted();
    out.push(Block { kind: BlockKind::Slider, id: "mic".into(), icon: if muted { "microphone-slash" } else { "microphone" }.into(), value: if muted { 0.0 } else { snd.mic_volume() }, ..Default::default() });
    out.push(Block { kind: BlockKind::Gap, height: 4.0, ..Default::default() });
    for d in &snd.sources {
        let on = d.name == snd.default_source;
        out.push(Block { kind: BlockKind::Row, id: format!("in:{}", d.name), icon: device_icon(d, true).into(), picture: device_picture(d), title: audio::list_name(d), highlighted: on, trailing: if on { "check".into() } else { String::new() }, ..Default::default() });
    }
}

/// Control Center → Sound (SoundPage.qml): the outputs, the apps playing
/// (each: its icon mutes, its volume, its output; `pick`: the app whose
/// outputs are listed under it, to move it), and the microphone when
/// Settings says (`controlCenter.micInSound`)
pub fn sound_page(snd: &Sound, profiles: &[Profile], mic_in_sound: bool, pick: &str) -> Page {
    sound_page_with(snd, profiles, mic_in_sound, pick, &|class| crate::icon_theme::for_class(class).map(|p| p.to_string_lossy().into_owned()).unwrap_or_default())
}

/// The same with the apps' icons found by `icon` (a file, "" none)
pub fn sound_page_with(snd: &Sound, profiles: &[Profile], mic_in_sound: bool, pick: &str, icon: &dyn Fn(&str) -> String) -> Page {
    let mut blocks = vec![head("Output", 0.0)];
    for d in &snd.sinks {
        blocks.push(Block { kind: BlockKind::Row, id: format!("out:{}", d.name), icon: device_icon(d, false).into(), picture: device_picture(d), title: audio::list_name(d), highlighted: d.name == snd.default_sink, ..Default::default() });
    }
    for p in profiles {
        let icon = match p.kind.as_str() {
            "display" => "monitor",
            "headphones" => "headphones",
            _ => "speaker-hifi",
        };
        blocks.push(Block { kind: BlockKind::Row, id: format!("prof:{}", p.id), icon: icon.into(), title: p.name.clone(), busy: p.busy, ..Default::default() });
    }
    let apps = appmix::apps(snd, false);
    if !apps.is_empty() {
        blocks.push(head("Applications", 1.0));
    }
    for a in &apps {
        let id = format!("app:{}", a.key);
        // (its output: a small button that lists the outputs under it; one output only: nothing to pick)
        let action = if snd.sinks.len() > 1 { appmix::app_output_icon(a, snd).to_string() } else { String::new() };
        blocks.push(Block { kind: BlockKind::App, id: id.clone(), icon: "app-window".into(), picture: icon(&a.icon), title: a.name.clone(), status: appmix::output_label(a, snd), action, flag: a.muted, highlighted: pick == a.key, ..Default::default() });
        if pick == a.key && snd.sinks.len() > 1 {
            let on = a.sink();
            for d in &snd.sinks {
                let here = on == Some(d.index);
                blocks.push(Block { kind: BlockKind::Row, id: format!("mixto:{}\u{1f}{}", a.key, d.name), icon: appmix::output_icon(appmix::output_kind(d)).into(), title: audio::list_name(d), highlighted: here, trailing: if here { "check".into() } else { String::new() }, ..Default::default() });
            }
        }
        blocks.push(Block { kind: BlockKind::Slider, id, icon: if a.muted { "speaker-x" } else { "speaker-high" }.into(), value: if a.muted { 0.0 } else { a.volume.min(1.0) }, ..Default::default() });
    }
    if mic_in_sound {
        mic_blocks(snd, &mut blocks, true);
    }
    settings_row(&mut blocks);
    Page { name: "sound".into(), title: "Sound".into(), blocks, ..Default::default() }
}

/// A Sound page row's app and output ("mixto:<app>\u{1f}<output>")
pub fn mix_target(id: &str) -> Option<(&str, &str)> {
    id.strip_prefix("mixto:")?.split_once('\u{1f}')
}

/// Every tile's page ends with a row to its settings, as the shell's pages
/// do (host cc.rs settings_link): here, Sound's
fn settings_row(blocks: &mut Vec<Block>) {
    blocks.push(Block { kind: BlockKind::Gap, height: 6.0, ..Default::default() });
    blocks.push(Block { kind: BlockKind::Row, id: "settings".into(), icon: "gear-six".into(), title: "Sound settings…".into(), ..Default::default() });
}

/// Control Center → Microphone (MicPage.qml)
pub fn mic_page(snd: &Sound) -> Page {
    let mut blocks = Vec::new();
    mic_blocks(snd, &mut blocks, false);
    settings_row(&mut blocks);
    Page { name: "mic".into(), title: "Microphone".into(), blocks, ..Default::default() }
}

/// The pages drawn from the sound server here (the rest come from the shell)
pub fn local(page: &str) -> bool {
    page == "sound" || page == "mic"
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_graph_fills_its_box() {
        // a minute of readings: from the left edge to the right one
        let v: Vec<f64> = (0..80).map(f64::from).collect();
        let (line, fill) = graph_paths(&graph_levels(&v, 0.0), 320.0);
        assert!(line.starts_with("M 0.0 ") && line.ends_with("L 320.0 1.0"), "{line}");
        assert!(fill.ends_with("L 320.0 46.0 L 0.0 46.0 Z"));
        // fewer: they end at the right edge, and the area starts with them
        let (line, fill) = graph_paths(&graph_levels(&[0.0, 1.0], 1.0), 368.0);
        assert_eq!(line, "M 361.8 45.0 L 368.0 1.0");
        assert!(fill.ends_with("L 361.8 46.0 Z"));
        assert_eq!(graph_paths(&[0.5], 320.0), Default::default());
    }

    #[test]
    fn modules_from_the_shell() {
        let v = json!({"modules": {"wifi": {"label": "Wi-Fi", "icon": "wifi-high", "on": true, "status": "Home"}, "warp": {"usable": false, "why": "Needs warp-cli"}, "sharing": {"menu": [{"text": "No one", "checked": true}, {"sep": true}]}},
            "media": {"has": true, "title": "Song", "art": "file:///tmp/a.png", "playing": true}, "avatar": "file:///home/u/.face"});
        let s = Said::from(&v);
        assert!(s.modules["wifi"].on && s.usable("wifi") && s.usable("never-said"));
        assert!(!s.usable("warp"));
        assert_eq!(s.modules["warp"].why, "Needs warp-cli");
        assert_eq!(s.modules["sharing"].menu.len(), 2);
        assert!(s.modules["sharing"].menu[0].checked && s.modules["sharing"].menu[1].separator);
        assert_eq!((s.media.art.as_str(), s.avatar.as_str()), ("/tmp/a.png", "/home/u/.face"));
        assert_eq!(Said::from(&json!(null)), Said::default());
        let s = Said::from(&json!({"profiles": [{"name": "HDMI", "kind": "display", "busy": false}]}));
        assert_eq!(s.profiles[0].name, "HDMI");
    }

    #[test]
    fn wrapped_text_grows() {
        assert_eq!(text_height("", 12.0, 300.0), 0.0);
        let one = text_height("short", 12.0, 300.0);
        assert_eq!(one, 16.0);
        assert_eq!(text_height(&"word ".repeat(28), 12.0, 300.0), 4.0 * 16.0); // (140 characters, 48 a line, a tenth lost to wrapping)
        assert_eq!(text_height(&"word ".repeat(9), 12.0, 300.0), 16.0); // (45: one line, no slack)
        assert_eq!(text_height(&"漢".repeat(40), 12.0, 300.0), 2.0 * 16.0); // (wide: 80 columns)
        let devs = audio::Device { name: "bluez_output.x".into(), description: "WH-1000XM5".into(), bluetooth: true, ..Default::default() };
        assert!(device_picture(&devs).ends_with("headphones.svg"));
        let buds = audio::Device { description: "realme Buds T100".into(), bluetooth: true, ..Default::default() };
        assert!(device_picture(&buds).ends_with("earbuds.svg"));
    }

    #[test]
    fn pages_from_the_shell() {
        let p = Page::from(&json!({"name": "wifi", "title": "Wi-Fi", "switch": true, "switchOn": true, "blocks": [
            {"t": "row", "id": "n0", "title": "Home", "hl": true, "trail": "lock-simple"},
            {"t": "row", "id": "n1", "title": "Cafe"},
            {"t": "pass", "id": "n1"},
            {"t": "note", "text": "Wrong password", "tone": "danger"},
            {"t": "row", "id": "join", "title": "Join other network…"},
            {"t": "mystery"}]}));
        assert_eq!(p.switch_label, "Use Wi-Fi");
        assert_eq!(p.blocks.len(), 5);
        assert_eq!(p.blocks[3].title, "Wrong password");
        assert_eq!(p.blocks[3].tone, Tone::Danger);
        assert_eq!(groups(&p.blocks), vec![(true, false), (false, true), (false, true), (true, false), (true, true)]);
        let c = Page::from(&json!({"title": "Caffeine", "switchLabel": "Keep the screen awake"}));
        assert_eq!(c.switch_label, "Keep the screen awake");
    }

    fn dev(name: &str, desc: &str) -> audio::Device {
        audio::Device { name: name.into(), description: desc.into(), volume: 0.5, ..Default::default() }
    }

    #[test]
    fn the_sound_page_from_the_server() {
        let snd = Sound {
            up: true,
            default_sink: "a".into(),
            default_source: "m".into(),
            sinks: vec![dev("a", "Speakers"), dev("hdmi-b", "Monitor")],
            sources: vec![dev("m", "Built-in mic")],
            streams: vec![audio::Stream { index: 7, name: "Music".into(), volume: 0.4, ..Default::default() }, audio::Stream { index: 8, name: "click".into(), binary: "pw-play".into(), ..Default::default() }],
        };
        let p = sound_page_with(&snd, &[], false, "", &|_| String::new());
        let kinds: Vec<BlockKind> = p.blocks.iter().map(|b| b.kind).collect();
        use BlockKind::*;
        // (and every page's last row: its settings)
        assert_eq!(kinds, vec![Head, Row, Row, Head, App, Slider, Gap, Row]);
        assert_eq!((p.blocks[7].id.as_str(), p.blocks[7].title.as_str()), ("settings", "Sound settings…"));
        assert!(p.blocks[1].highlighted && !p.blocks[2].highlighted);
        assert_eq!(p.blocks[2].icon, "monitor");
        assert_eq!(p.blocks[5].value, 0.4);
        // (the app by its key; its output button, two outputs to pick from)
        assert_eq!((p.blocks[4].id.as_str(), p.blocks[4].action.as_str()), ("app:music", "speaker-high"));
        let p = sound_page_with(&snd, &[], true, "", &|_| String::new());
        assert_eq!(p.blocks.iter().filter(|b| b.kind == Slider).count(), 2);
        assert!(p.blocks[p.blocks.len() - 3].highlighted);
        // its outputs listed under it, to move it
        let p = sound_page_with(&snd, &[], false, "music", &|c| format!("/icons/{c}.png"));
        let kinds: Vec<BlockKind> = p.blocks.iter().map(|b| b.kind).collect();
        assert_eq!(kinds, vec![Head, Row, Row, Head, App, Row, Row, Slider, Gap, Row]);
        assert_eq!(p.blocks[4].picture, "/icons/.png");
        assert_eq!(mix_target(&p.blocks[6].id), Some(("music", "hdmi-b")));
        assert_eq!(mix_target("out:a"), None);
        let prof = [Profile { name: "Monitor speakers".into(), kind: "display".into(), busy: true, id: "card\u{1f}hdmi".into() }];
        let p = sound_page_with(&snd, &prof, false, "", &|_| String::new());
        assert_eq!((p.blocks[3].id.as_str(), p.blocks[3].icon.as_str(), p.blocks[3].busy), ("prof:card\u{1f}hdmi", "monitor", true));
        assert!(p.blocks[1].picture.ends_with("laptop.svg"));
        assert_eq!(p.blocks[2].picture, "");
        let none = mic_page(&Sound::default());
        assert_eq!(none.blocks[0].kind, Note);
        assert_eq!(none.blocks.last().unwrap().id, "settings");
    }
}
