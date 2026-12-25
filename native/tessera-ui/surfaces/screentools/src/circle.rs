//! Circle to Search (Rust only: RUST-ONLY.md, "Screen tools"). The shell's
//! `select` = "circle" (the shortcut, Settings, a trackpad hold) opens it on
//! that screen:
//!
//! 1. The window maps empty and takes the keyboard while grim pictures the
//!    screen (the picture everything circled is cut from, so nothing of ours
//!    is in it); then a glow breathes along the four edges and the screen
//!    dims a little, rippling out from the pointer (a gesture) or rising from
//!    the bottom (a key). circle.slint draws it all; Reduce Motion: a fade,
//!    the glow still.
//! 2. Circle or scribble round anything (a straight drag is a box); the stroke
//!    follows the hand in the window's own callbacks, as the region
//!    selector's. Let go: the area is cut from the picture (a JPEG in the
//!    runtime folder's tessera-ai, owner-only, as Ask AI's), and an input bar
//!    comes in beside it: its thumbnail, "Ask about this…", Send, and the
//!    chips What is this?, Search the web, Copy text, Translate.
//! 3. Asking streams the answer into a card under the bar (the person's model
//!    from Settings → AI, through core's ai: models, keys, stream), the glow
//!    quickening while it thinks; "Continue in sidebar" hands the picture,
//!    question and answer to the sidebar's chat (`ai.continueCircle`).
//!    Search the web: tessera-web, Tessera's quick-look browser, grows out
//!    of the circled area as the film shows it (web_search), else the
//!    shell's lens-upload.py (the browser uploads it);
//!    Copy text: tesseract on the area, if installed; Translate (Live
//!    Translate): Live Text reads the area, translate.rs groups its words
//!    into paragraphs, and each is translated (core's ai::translate: a model
//!    on this computer first, else the chosen model or translate-shell after
//!    asking "Send the text to … ?") and laid over the picture where it was,
//!    with Show original / Show translation and Copy. No Tesseract: a model
//!    that reads pictures translates it in the card, as before.
//! 4. Esc, a right click or the card's close: it plays back out, hides, and
//!    the glass goes with it. A press outside the bar starts a new circle.
//!
//! Errors say how to fix them: no model ("Set up AI in Settings → AI", with a
//! button there), no credential, a model that can't see, offline (Try
//! again), Lens failing, no Tesseract (Install).

use super::geometry::{stroke_box, stroke_kind, Rect, Stroke};
use super::translate as tr;
use super::{ic, Bridge, M};
use crate::services::ai::on_screen::{self, Apps};
use crate::services::ai::translate::{self as lt, Route};
use crate::services::ai::models::{self, Model, Opts, Settings};
use crate::services::ai::{keys::Keys, prompt, stream, Chat, Event, CIRCLE_QUESTION};
use crate::services::ai::cloud_ask::{self, Feature};
use crate::services::hypr::Glass;
use crate::theme;
use crate::ui;
use crate::wayland::{Spec, State, Surface};
use serde_json::{json, Value};
use slint::platform::Key;
use slint::{ComponentHandle, ModelRc, SharedPixelBuffer, SharedString, VecModel};
use smithay_client_toolkit::shell::wlr_layer::{Anchor, KeyboardInteractivity, Layer};
use std::cell::RefCell;
use std::process::{Command, Stdio};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Duration;

/// Off until its input bar is verified: in the sandbox (13 Nov) the glow,
/// the circling, the bar and Esc worked, but a click on a chip and typed
/// text drew no change, so the answer path is unchecked. Off, "circle"
/// opens the region selector's circle mode, as before.
pub const ENABLED: bool = true;

const NS: &str = "tessera:circle";
/// circle.slint's exit (320 ms), and a frame to spare
const EXIT_MS: u64 = 360;
/// The picture's longest side for the model (larger costs more, reads no better)
const MAX_SIDE: u32 = 1568;

/// What the chips are, in order
const CHIPS: [(&str, &str); 4] = [("What is this?", "question"), ("Search the web", "magnifying-glass"), ("Copy text", "text-t"), ("Translate", "translate")];

/// The chips shown (indexes into CHIPS): "Search the web" only while the
/// setting circle.webSearch is on (#1058)
pub fn shown_chips(web: bool) -> Vec<usize> {
    (0..CHIPS.len()).filter(|&i| i != 1 || web).collect()
}

/// Settings → Appearance → Circle to Search: the "Search the web" chip (on
/// unless turned off)
pub fn web_search_on(cfg: &Value) -> bool {
    cfg["circle"]["webSearch"].as_bool().unwrap_or(true)
}

/// You said yes, once, to the circled picture going to Google (#1058)
pub fn lens_accepted(cfg: &Value) -> bool {
    cfg["circle"]["lensAccepted"].as_bool().unwrap_or(false)
}

/// Whether Enter with nothing typed (and the button beside the field)
/// searches the web: only while nothing has been done yet with what's
/// circled. The field empties as a question is sent, so a second Enter
/// would have sent the picture to Google and put the answer away.
pub fn enter_searches(no_web: bool, used: bool) -> bool {
    !no_web && !used
}

/// What's asked before the first upload
pub const LENS_NOTICE: &str = "The circled picture will be sent to Google to search with it.";

/// Search the web in tessera-web (the film's beat): the area lifts (up),
/// then the window grows round it and the picture settles (go): circle.slint's
/// web-up and web-go. Reduce motion: the bar's fade alone
pub const WEB_UP_MS: u64 = 300;
pub const WEB_GO_MS: u64 = 750;

/// How long the lift and growth take before the overlay may fade (Reduce
/// motion: no growth, only the bar's 150 ms fade)
pub fn web_anim_ms(reduce: bool) -> u64 {
    if reduce {
        150
    } else {
        WEB_UP_MS + WEB_GO_MS
    }
}

/// How long tessera-web's window is waited for before the browser opens
/// Lens instead (WebKit's first start can take a few seconds)
const WEB_TIMEOUT: Duration = Duration::from_secs(10);

/// tessera-web's window for Search the web: about 66% × 70% of the screen,
/// centred (its window rules' size), in this screen's logical pixels
pub fn web_window(sw: f32, sh: f32) -> Rect {
    let (w, h) = ((sw * 0.66).round(), (sh * 0.70).round());
    Rect::new(((sw - w) / 2.0).round(), ((sh - h) / 2.0).round(), w, h)
}

/// tessera-web's bar, as tessera-web lays it out (tessera_core::weblink::bar,
/// the one set of numbers both use): its height, and the address pill's
/// picture, a 22 px square at x 130, y 14 from the window's top-left
/// (circle.slint draws the bar with the same numbers, set from here)
use crate::weblink::bar as web_bar;
pub const WEB_BAR_H: f32 = web_bar::H as f32;

/// Where the circled picture settles: exactly on the pill's thumbnail
/// (covered, as tessera-web shows it), so the hand-off doesn't jump
pub fn web_slot(win: Rect) -> Rect {
    let t = web_bar::THUMB as f32;
    Rect::new(win.x + web_bar::THUMB_X as f32, win.y + web_bar::THUMB_Y as f32, t, t)
}

/// The screen's place in Hyprland's layout (logical pixels): --at is given
/// in the layout's coordinates, as a window's position is
fn monitor_origin(output: &str) -> (f32, f32) {
    let mons = crate::services::hypr::request("j/monitors").ok().and_then(|s| serde_json::from_str::<Value>(&s).ok()).unwrap_or_default();
    mons.as_array()
        .and_then(|a| a.iter().find(|m| m["name"].as_str() == Some(output)))
        .map(|m| (m["x"].as_f64().unwrap_or(0.0) as f32, m["y"].as_f64().unwrap_or(0.0) as f32))
        .unwrap_or((0.0, 0.0))
}

/// The circled area, cut out: the JPEG's path, it in base64, the thumbnail (w, h, RGBA)
pub struct Crop {
    path: String,
    b64: String,
    thumb: (u32, u32, Vec<u8>),
}

/// The JPEG goes with the crop (a new circle, Restart, the circle closing):
/// it's a private picture of the screen in the in-memory runtime folder.
/// One handed on (Continue in chat) has its path taken out first.
impl Drop for Crop {
    fn drop(&mut self) {
        if !self.path.is_empty() {
            let _ = std::fs::remove_file(&self.path);
        }
    }
}

/// What an error's button does
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Fix {
    #[default]
    None,
    /// Settings → AI
    Settings,
    /// the same again
    Retry,
    /// tesseract, through Software Update (as Live Text's Install)
    Install,
    /// yes to the circled picture going to Google (asked once: #1058)
    SendToGoogle,
    /// yes to the circled text going to a cloud model to translate (asked each time)
    SendToCloud,
    /// yes to the circled picture going to a cloud model for an answer ("Send
    /// to <model>?": the one cloud ask, each time unless the setting says not)
    AskCloud,
}

impl Fix {
    fn label(self) -> &'static str {
        match self {
            Fix::None => "",
            Fix::Settings => "Open AI settings",
            Fix::Retry => "Try again",
            Fix::Install => "Install",
            Fix::SendToGoogle => "Send to Google",
            Fix::SendToCloud => "Send",
            Fix::AskCloud => cloud_ask::prompt(Feature::Circle, "", "").send,
        }
    }
}

/// Why nothing of an area may leave the computer (None: it may): the one
/// decision, core's on_screen. Only the focused window's app was asked about
/// before, so a password manager beside it went out (24 Dec)
fn kept_here(cfg: &Value, apps: &Apps, r: Rect) -> Option<&'static str> {
    on_screen::kept_here(cfg, apps, (r.x, r.y, r.w, r.h)).map(on_screen::Kept::why)
}

/// Messages from the window's callbacks and the threads
pub enum Cm {
    /// the windows on the screen as it opened (this opening's)
    Windows(u64, Vec<Rect>),
    /// the screen's picture (gen, it, the pointer on this screen)
    /// and the apps' windows in it (None: can't tell)
    Captured(u64, Option<Arc<image::RgbaImage>>, Option<(f32, f32)>, Apps),
    /// a circle was drawn round this area
    Chosen(Rect),
    /// a press outside the bar and card: a new circle begins
    Restart,
    Cropped(u64, Result<Crop, String>),
    Dismiss,
    Chip(i32),
    Ask(String),
    StatusAct,
    AnswerAct,
    CopyAnswer,
    /// the answer card's Read aloud, its Stop, New chat
    CardAct(String),
    Continue,
    Ai(Event),
    /// the request never started: why, and the way to fix it
    AiFailed(u64, String, Fix),
    Lens(u64, Value),
    /// Search the web: tessera-web's window opened (true), or it couldn't
    /// start or never showed (false: the browser opens Lens instead)
    Web(u64, bool),
    /// Search the web: the lift and the growth have played
    WebPlayed(u64),
    /// tesseract's text, or why there's none
    Text(u64, Result<String, String>),
    /// the translation (tesseract, then translate-shell)
    Translated(u64, Result<String, String>),
    /// Translate: the paragraphs read (their colours sampled), how they'd
    /// be translated, and whether the window is a private app's
    TrRoute(u64, Vec<tr::Block>, Route, bool),
    /// Translate: one translation per paragraph, or why not
    TrDone(u64, Result<Vec<String>, String>),
    /// the status row's second button (Not now)
    StatusAct2,
    /// Show original / Show translation
    TrToggle,
    TrCopy,
    /// Read the translation aloud / Stop (host tts.rs)
    TrRead,
    Hide(u64),
}

fn to_part(st: &State) -> impl Fn(Cm) + Clone + 'static {
    let to = st.shell.sender(super::NAME);
    move |m| to(Box::new(M::Circle(m)))
}

/// The stroke as it's drawn (in the window's callbacks: the frame after a
/// move shows it)
#[derive(Default)]
struct Drag {
    dragging: bool,
    stroke: Vec<(f32, f32)>,
    path: String,
    w: f32,
    h: f32,
    /// the windows under it: a click takes one whole
    windows: Vec<Rect>,
    /// nothing was circled as the press began (else a click only clears it)
    fresh: bool,
}

impl Drag {
    /// The last `n` points as a path (the trail's brighter part, near the pointer)
    fn tail(&self, n: usize) -> String {
        let pts = &self.stroke[self.stroke.len().saturating_sub(n)..];
        let mut s = String::new();
        for (i, p) in pts.iter().enumerate() {
            s += &format!("{} {:.1} {:.1} ", if i == 0 { "M" } else { "L" }, p.0, p.1);
        }
        if pts.len() == 1 {
            s += &format!("L {:.1} {:.1}", pts[0].0 + 0.01, pts[0].1);
        }
        s
    }

    /// The whole stroke and its trail, to the window
    fn show(&self, ui: &ui::CircleSearch) {
        ui.set_stroke(self.path.as_str().into());
        ui.set_stroke_mid(self.tail(60).into());
        ui.set_stroke_head(self.tail(22).into());
        // (its box: the trail's colours run across the stroke, not the screen)
        let (mut x0, mut y0, mut x1, mut y1) = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
        for p in &self.stroke {
            (x0, y0, x1, y1) = (x0.min(p.0), y0.min(p.1), x1.max(p.0), y1.max(p.1));
        }
        if x0 <= x1 {
            let pad = 16.0;
            ui.set_stroke_box_x(x0 - pad);
            ui.set_stroke_box_y(y0 - pad);
            ui.set_stroke_box_w(x1 - x0 + 2.0 * pad);
            ui.set_stroke_box_h(y1 - y0 + 2.0 * pad);
        }
    }
}

struct Win {
    output: String,
    surface: Rc<Surface>,
    ui: ui::CircleSearch,
    a11y: Option<crate::a11y::A11y>,
    glass_sent: String,
    /// the buttons, in place (rows.rs): remade as one began to work, the one
    /// under the pointer lost its hover and the next click could be lost
    chips: tessera_core::rows::Rows<ui::CsChip>,
    modes: tessera_core::rows::Rows<ui::StMode>,
}

/// The edge light's thread: told to stop, whether the AI works, and whether
/// its last frame reached the window (it draws the next only then)
#[derive(Default)]
struct FxRun {
    stop: AtomicBool,
    busy: AtomicBool,
    shown: AtomicBool,
    started: AtomicBool,
    /// the window's `calm` (0..1, f32 bits): 1 once something is circled,
    /// when the light draws in to a quarter of its spread
    calm: AtomicU32,
}

/// What was asked last (Try again asks it again)
#[derive(Clone, Default)]
struct Asked {
    shown: String,
    prompt: String,
    translate: bool,
}

#[derive(Default)]
pub struct Circle {
    win: Option<Win>,
    open: bool,
    screen: String,
    /// this opening's, then this circle's number: replies of an older one are dropped
    gen: u64,
    /// the hide timer's own count: only open and close change it (audit #15:
    /// a Restart during the exit bumped gen, the Hide was dropped, and the
    /// faded-out window stayed mapped, taking every click)
    hide_gen: u64,
    shot: Option<Arc<image::RgbaImage>>,
    /// whose windows that picture shows
    apps: Apps,
    drag: Rc<RefCell<Drag>>,
    crop: Option<Crop>,
    cropping: bool,
    /// a chip or question that came before the cut was ready
    pending: Option<Cm>,
    chips: [(bool, bool); 4],
    status_fix: Fix,
    /// Lens (true) or Copy text failed: which Try again means
    status_lens: bool,
    /// Translate failed: Try again translates again
    status_tr: bool,
    /// the circled area (logical px): where the translation is laid
    sel: Rect,
    /// Translate: the Live Text reading waited for (its key), the
    /// paragraphs, their translations, the route, and which is shown
    tr_key: String,
    tr_blocks: Vec<tr::Block>,
    tr_out: Vec<String>,
    tr_route: Option<Route>,
    tr_show: bool,
    /// opened by the Lens shortcut: what's circled is searched for at once
    search_first: bool,
    /// something was asked, copied or translated for this circle
    used: bool,
    /// "Search the web" hidden by the setting (this opening's)
    no_web: bool,
    /// said yes to Google this session (the settings file may not have caught up)
    lens_ok: bool,
    /// Search the web in tessera-web: playing (its window waited for), its
    /// window there, and the animation played (the overlay fades when both)
    web: bool,
    web_open: bool,
    web_played: bool,
    asked: Asked,
    answer: String,
    /// the answer as the model wrote it (Markdown: for the sidebar)
    raw: String,
    answer_fix: Fix,
    ai_gen: u64,
    ai_next: u64,
    /// the question "Send to <model>?" is about (not asked yet)
    waiting: Option<Asked>,
    /// said Send to "Send to <model>?" for the request about to go (once)
    cloud_yes: bool,
    /// a private app is in the circled area: nothing goes to the cloud, nor into the thread
    ai_private: bool,
    /// tesseract's languages (the shell's pick)
    langs: String,
    cancel: Arc<AtomicU64>,
    model: Model,
    hide: slint::Timer,
    later: slint::Timer,
    /// the edge light's thread (edgefx.rs), while it shows
    fx_run: Option<Arc<FxRun>>,
}

/// The model that reads the circled picture: the chosen one (`ai.model`)
/// when it's one of theirs, else the one registry's cloud model (a model on
/// this computer that reads pictures, chosen as theirs, is used as it is)
fn selected(cfg: &Value) -> Model {
    let list = models::read(&cfg["ai"]["models"]);
    let want = cfg["ai"]["model"].as_str().unwrap_or("");
    list.iter().find(|m| m.key == want).cloned().unwrap_or_else(|| crate::services::ai::registry::cloud(cfg))
}

/// base64 (standard, padded)
fn base64(data: &[u8]) -> String {
    const A: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for c in data.chunks(3) {
        let n = (c[0] as u32) << 16 | (*c.get(1).unwrap_or(&0) as u32) << 8 | *c.get(2).unwrap_or(&0) as u32;
        out.push(A[(n >> 18) as usize & 63] as char);
        out.push(A[(n >> 12) as usize & 63] as char);
        out.push(if c.len() > 1 { A[(n >> 6) as usize & 63] as char } else { '=' });
        out.push(if c.len() > 2 { A[n as usize & 63] as char } else { '=' });
    }
    out
}

/// An answer's Markdown as plain text for the card: no **, no #, bullets as •
pub fn plain(md: &str) -> String {
    let mut out = Vec::new();
    for line in md.lines() {
        let t = line.trim_start();
        let indent = &line[..line.len() - t.len()];
        let t = if let Some(r) = t.strip_prefix("- ").or_else(|| t.strip_prefix("* ")) {
            format!("{indent}• {r}")
        } else if t.starts_with('#') {
            t.trim_start_matches('#').trim_start().to_string()
        } else if t.starts_with("```") {
            continue;
        } else {
            line.to_string()
        };
        out.push(t.replace("**", "").replace("__", "").replace('`', ""));
    }
    out.join("\n").trim_end().to_string()
}

/// A language's English name for the prompt (sidebar.translateTarget's codes;
/// Live Translate's are core's translate::language_name)
pub fn language(code: &str) -> String {
    let n = match code {
        "en" => "English",
        "de" => "German",
        "fr" => "French",
        "es" => "Spanish",
        "it" => "Italian",
        "pt" => "Portuguese",
        "nl" => "Dutch",
        "pl" => "Polish",
        "ru" => "Russian",
        "uk" => "Ukrainian",
        "tr" => "Turkish",
        "ar" => "Arabic",
        "hi" => "Hindi",
        "ja" => "Japanese",
        "ko" => "Korean",
        "zh" | "zh-CN" => "Chinese",
        "sv" => "Swedish",
        "da" => "Danish",
        "no" | "nb" => "Norwegian",
        "fi" => "Finnish",
        "el" => "Greek",
        "cs" => "Czech",
        _ => return if code.is_empty() { "English".into() } else { code.to_string() },
    };
    n.to_string()
}

/// "Copied 12 words"
pub fn copied(text: &str) -> String {
    let n = text.split_whitespace().count();
    format!("Copied {n} {}", if n == 1 { "word" } else { "words" })
}

/// The area of the screen's picture under `r` (logical px; the picture in
/// the output's pixels), as a JPEG for the model and a small thumbnail
fn cut(img: &image::RgbaImage, r: Rect, w: f32) -> Result<Crop, String> {
    let s = img.width() as f32 / w.max(1.0);
    let x = ((r.x * s).floor().max(0.0) as u32).min(img.width().saturating_sub(1));
    let y = ((r.y * s).floor().max(0.0) as u32).min(img.height().saturating_sub(1));
    let cw = ((r.w * s).ceil() as u32).clamp(1, img.width() - x);
    let ch = ((r.h * s).ceil() as u32).clamp(1, img.height() - y);
    let part = image::imageops::crop_imm(img, x, y, cw, ch).to_image();
    let long = cw.max(ch);
    let big = if long > MAX_SIDE {
        let k = MAX_SIDE as f32 / long as f32;
        image::imageops::resize(&part, ((cw as f32 * k).round() as u32).max(1), ((ch as f32 * k).round() as u32).max(1), image::imageops::FilterType::Triangle)
    } else {
        part.clone()
    };
    let rgb = image::DynamicImage::ImageRgba8(big).to_rgb8();
    let mut jpeg = Vec::new();
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut jpeg, 85).encode_image(&rgb).map_err(|e| e.to_string())?;
    // (owner-only, beside Ask AI's: the host clears ones over a day old)
    let dir = std::path::PathBuf::from(std::env::var_os("XDG_RUNTIME_DIR").unwrap_or_else(|| "/tmp".into())).join("tessera-ai");
    {
        use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
        let _ = std::fs::DirBuilder::new().recursive(true).mode(0o700).create(&dir);
        // (ones left from before, a crash or a chat that took one: a day on)
        super::session::prune_old(&dir, "shot-circle-", Duration::from_secs(86_400));
        let path = dir.join(format!("shot-circle-{}.jpg", crate::util::now_ms()));
        let mut f = std::fs::OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(&path).map_err(|e| e.to_string())?;
        std::io::Write::write_all(&mut f, &jpeg).map_err(|e| e.to_string())?;
        // the thumbnail: its short side 96 px (the bar shows 44 px, covered)
        let k = (96.0 / cw.min(ch) as f32).min(1.0);
        let t = image::imageops::thumbnail(&part, ((cw as f32 * k).round() as u32).max(1), ((ch as f32 * k).round() as u32).max(1));
        Ok(Crop { path: path.to_string_lossy().into_owned(), b64: base64(&jpeg), thumb: (t.width(), t.height(), t.into_raw()) })
    }
}

/// The screen's picture (grim, the whole output) and the pointer on it
fn capture(output: &str, pointer: bool) -> (Option<image::RgbaImage>, Option<(f32, f32)>) {
    let at = if pointer {
        let j = |c: &str| crate::services::hypr::request(c).ok().and_then(|s| serde_json::from_str::<Value>(&s).ok()).unwrap_or_default();
        let (c, mons) = (j("j/cursorpos"), j("j/monitors"));
        let m = mons.as_array().and_then(|a| a.iter().find(|m| m["name"].as_str() == Some(output)).cloned()).unwrap_or_default();
        c["x"].as_f64().map(|x| ((x - m["x"].as_f64().unwrap_or(0.0)) as f32, (c["y"].as_f64().unwrap_or(0.0) - m["y"].as_f64().unwrap_or(0.0)) as f32))
    } else {
        None
    };
    let out = Command::new("grim").args(["-l", "0", "-o", output, "-"]).stdin(Stdio::null()).stderr(Stdio::null()).output();
    let img = out.ok().filter(|o| o.status.success()).and_then(|o| image::load_from_memory(&o.stdout).ok()).map(|i| i.to_rgba8());
    (img, at)
}

impl Circle {
    fn window(&mut self, st: &mut State, output: &str) -> bool {
        if self.win.as_ref().is_some_and(|w| w.output != output) {
            let w = self.win.take().unwrap();
            Glass::clear_now(&w.output, NS);
            st.drop_surface(&w.surface);
        }
        if self.win.is_some() {
            return true;
        }
        let Some(wl) = st.output_named(output) else { return false };
        let surface = st.prepare_surface(Spec {
            layer: Layer::Overlay,
            namespace: NS,
            output: Some((&wl, output)),
            anchor: Anchor::TOP | Anchor::BOTTOM | Anchor::LEFT | Anchor::RIGHT,
            size: (0, 0),
            exclusive: -1,
            keyboard: KeyboardInteractivity::None,
            margin_left: 0,
        });
        let ui = ui::CircleSearch::new().expect("CircleSearch");
        st.shell.apply_theme(&ui.global::<ui::Theme>());
        let to = to_part(st);
        {
            let (d, weak, to) = (self.drag.clone(), ui.as_weak(), to.clone());
            ui.on_down(move |x, y, right| {
                let Some(ui) = weak.upgrade() else { return };
                if right {
                    to(Cm::Dismiss);
                    return;
                }
                let fresh = !ui.get_chosen();
                if !fresh {
                    to(Cm::Restart);
                }
                let mut d = d.borrow_mut();
                d.fresh = fresh;
                let p = (x.clamp(0.0, d.w), y.clamp(0.0, d.h));
                d.stroke = vec![p];
                d.path = format!("M {:.1} {:.1} L {:.1} {:.1}", p.0, p.1, p.0 + 0.01, p.1);
                d.dragging = true;
                ui.set_chosen(false);
                ui.set_card(false);
                d.show(&ui);
                ui.set_dragging(true);
            });
        }
        {
            let (d, weak) = (self.drag.clone(), ui.as_weak());
            ui.on_moved_to(move |x, y| {
                let mut d = d.borrow_mut();
                if !d.dragging {
                    return;
                }
                let p = (x.clamp(0.0, d.w), y.clamp(0.0, d.h));
                // (a point every 2 px is smooth enough)
                let last = *d.stroke.last().unwrap_or(&p);
                if (p.0 - last.0).hypot(p.1 - last.1) >= 2.0 {
                    d.stroke.push(p);
                    d.path += &format!(" L {:.1} {:.1}", p.0, p.1);
                    if let Some(ui) = weak.upgrade() {
                        d.show(&ui);
                    }
                }
            });
        }
        {
            let (d, weak, to) = (self.drag.clone(), ui.as_weak(), to.clone());
            ui.on_up(move |_, _| {
                let mut d = d.borrow_mut();
                if !d.dragging {
                    return;
                }
                d.dragging = false;
                let Some(ui) = weak.upgrade() else { return };
                ui.set_dragging(false);
                // (a click takes the window under it, as in the other modes)
                let r = if stroke_kind(&d.stroke) == Stroke::None {
                    let Some(&(x, y)) = d.stroke.first().filter(|_| d.fresh) else { return };
                    let Some(r) = d.windows.iter().find(|r| r.contains(x, y)).copied() else { return };
                    r
                } else {
                    stroke_box(&d.stroke, 12.0, d.w, d.h)
                };
                if r.w < 8.0 || r.h < 8.0 {
                    return;
                }
                ui.set_sel_x(r.x);
                ui.set_sel_y(r.y);
                ui.set_sel_w(r.w);
                ui.set_sel_h(r.h);
                ui.set_chosen(true);
                to(Cm::Chosen(r));
            });
        }
        {
            // a grip moved the circled area: circled again, as if drawn so
            let to = to.clone();
            ui.on_resized(move |x, y, w, h| {
                if w >= 8.0 && h >= 8.0 {
                    to(Cm::Chosen(Rect { x, y, w, h }));
                }
            });
        }
        {
            let (weak, to) = (ui.as_weak(), to.clone());
            ui.on_key(move |t| {
                if t == SharedString::from(Key::Escape) {
                    to(Cm::Dismiss);
                    return true;
                }
                // (the bar's modes, until something is circled)
                let is = |k: Key| t == SharedString::from(k);
                let by = if is(Key::Tab) || is(Key::RightArrow) { 1 } else if is(Key::Backtab) || is(Key::LeftArrow) { -1 } else { 0 };
                if by != 0 && weak.upgrade().is_some_and(|ui| !ui.get_chosen() && !ui.get_dragging()) {
                    super::pick_mode(super::geometry::mode_step("circle", by));
                    return true;
                }
                false
            });
        }
        let cb = |f: fn() -> Cm| {
            let to = to.clone();
            move || to(f())
        };
        ui.on_dismiss(cb(|| Cm::Dismiss));
        ui.on_status_act(cb(|| Cm::StatusAct));
        ui.on_status_act2(cb(|| Cm::StatusAct2));
        ui.on_tr_toggle(cb(|| Cm::TrToggle));
        ui.on_tr_copy(cb(|| Cm::TrCopy));
        ui.on_tr_read(cb(|| Cm::TrRead));
        ui.on_answer_act(cb(|| Cm::AnswerAct));
        ui.on_copy_answer(cb(|| Cm::CopyAnswer));
        ui.on_continue_sidebar(cb(|| Cm::Continue));
        {
            let to = to.clone();
            ui.on_card_act(move |w| to(Cm::CardAct(w.to_string())));
        }
        {
            let to = to.clone();
            ui.on_chip(move |i| to(Cm::Chip(i)));
        }
        {
            let to = to.clone();
            ui.on_ask(move |q| to(Cm::Ask(q.to_string())));
        }
        Self::icons(&ui, st.shell.look.material);
        ui.show().expect("show circle to search");
        let a11y = crate::a11y::A11y::new(&surface, st.tx.clone());
        let chips = tessera_core::rows::Rows::new();
        ui.set_chips(chips.model());
        let modes = tessera_core::rows::Rows::new();
        ui.set_modes(modes.model());
        ui.set_mode(super::geometry::mode_index("circle"));
        ui.on_mode_pick(|i| {
            if let Some(m) = usize::try_from(i).ok().and_then(|i| super::geometry::MODES.get(i)) {
                super::pick_mode(m.0);
            }
        });
        self.win = Some(Win { output: output.into(), surface, ui, a11y, glass_sent: String::new(), chips, modes });
        true
    }

    fn icons(ui: &ui::CircleSearch, m: bool) {
        ui.set_ic_send(ic("arrow-up", m));
        ui.set_ic_copy(ic("copy", m));
        ui.set_ic_speaker(ic("speaker-high", m));
        ui.set_ic_stop(ic("stop", m));
        ui.set_ic_close(ic("x", m));
        ui.set_ic_sidebar(ic("sidebar-simple", m));
        ui.set_ic_sparkle(ic("sparkle", m));
        ui.set_ic_gear(ic("gear", m));
        // (Search the web's window: tessera-web's bar)
        ui.set_ic_back(ic("arrow-left", m));
        ui.set_ic_forward(ic("arrow-right", m));
        ui.set_ic_reload(ic("arrow-clockwise", m));
        ui.set_ic_search(ic("magnifying-glass", m));
    }

    fn sync_chips(&self) {
        let Some(w) = &self.win else { return };
        let m = theme_material(&w.ui);
        let v: Vec<ui::CsChip> = shown_chips(!self.no_web)
            .into_iter()
            .map(|i| {
                let ((label, icon), (busy, done)) = (CHIPS[i], self.chips[i]);
                ui::CsChip { label: label.into(), icon: ic(icon, m), busy, done }
            })
            .collect();
        w.chips.set(v);
    }

    /// Made ahead (a moment after start) and hidden at once, so the first
    /// opening draws without building the window
    pub fn make_ahead(&mut self, st: &mut State, output: &str) {
        if self.win.is_none() && !self.open && self.window(st, output) {
            if let Some(w) = &self.win {
                w.surface.hide();
            }
        }
    }

    /// The picture on show, for the mode picked next
    pub fn held(&self) -> Option<super::Held> {
        let img = self.shot.clone().filter(|_| self.open)?;
        Some(super::Held { img, apps: self.apps.clone() })
    }

    /// The bar's buttons, while it shows
    pub fn bar(&mut self, st: &State, recording: bool) {
        if let Some(w) = self.win.as_ref().filter(|_| self.open) {
            w.modes.set(super::mode_rows(st.shell.look.material, recording));
        }
    }

    /// The shell's select became "circle". `held`: the picture the mode
    /// before was over; without one it's taken in `wait` ms, once what was
    /// over the screen has gone
    pub fn open(&mut self, st: &mut State, b: &Bridge, held: Option<super::Held>, wait: u64) {
        let output = if b.select_screen.is_empty() { super::focused_output(st, b).unwrap_or_default() } else { b.select_screen.clone() };
        if self.open && output == self.screen {
            self.search_first = b.select == "lens";
            if let Some(w) = &self.win {
                w.ui.set_hint(super::geometry::hint(&b.select).into());
            }
            return;
        }
        if !self.window(st, &output) {
            return;
        }
        self.hide.stop();
        self.later.stop();
        self.stop_ai();
        self.stop_fx();
        self.open = true;
        self.gen += 1;
        self.hide_gen += 1;
        self.screen = output.clone();
        self.shot = None;
        self.apps = None;
        self.waiting = None;
        self.crop = None;
        self.cropping = false;
        self.pending = None;
        self.chips = Default::default();
        self.tr_reset();
        self.asked = Asked::default();
        self.answer.clear();
        self.status_fix = Fix::None;
        self.answer_fix = Fix::None;
        self.web_reset();
        let (w, h) = super::output_size(st, &output);
        *self.drag.borrow_mut() = Drag { w, h, ..Default::default() };
        let pointer = b.select_from == "pointer";
        let reduce = st.shell.look.reduce_motion;
        st.shell.want("ai");
        self.used = false;
        self.search_first = b.select == "lens";
        // (its own shortcut searches whatever the setting says)
        self.no_web = !self.search_first && !web_search_on(&st.shell.cfg);
        self.sync_chips();
        let win = self.win.as_ref().unwrap();
        let ui = &win.ui;
        ui.set_open(false);
        ui.set_pointer_origin(pointer);
        ui.set_ox(w / 2.0);
        ui.set_oy(h);
        ui.set_reduce_motion(reduce);
        let style = super::edgefx::Style::chosen(st.shell.cfg["circle"]["glow"].as_str().unwrap_or(""));
        ui.set_edge_style(style.index());
        ui.set_fx_soft(slint::Image::default());
        ui.set_fx_dots(slint::Image::default());
        ui.set_busy(false);
        ui.set_can_search(enter_searches(self.no_web, false));
        ui.set_hint(super::geometry::hint(&b.select).into());
        ui.set_bar_bottom(super::geometry::toolbar_bottom(&st.shell.cfg, st.shell.look.material));
        ui.set_dragging(false);
        ui.set_stroke("".into());
        ui.set_stroke_mid("".into());
        ui.set_stroke_head("".into());
        ui.set_chosen(false);
        ui.set_thumb(slint::Image::default());
        ui.set_frozen(slint::Image::default());
        ui.set_question("".into());
        ui.set_card(false);
        self.set_status("", false);
        win.surface.layer.set_keyboard_interactivity(KeyboardInteractivity::Exclusive);
        st.set_input_region(&win.surface, None);
        win.surface.show(0, 0);
        ui.invoke_focus_keys();
        // the picture first (the window maps empty: nothing of ours in it), then the glow
        let (to, gen) = (to_part(st), self.gen);
        {
            // the windows a click takes
            let (to, output) = (to.clone(), output.clone());
            std::thread::spawn(move || {
                let j = |q: &str| crate::services::hypr::request(q).ok().and_then(|s| serde_json::from_str::<Value>(&s).ok()).unwrap_or_default();
                to(Cm::Windows(gen, super::geometry::windows_on(&j("j/monitors"), &j("j/clients"), &output)));
            });
        }
        if let Some(h) = held {
            to(Cm::Captured(gen, Some(h.img), None, h.apps));
            return;
        }
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(wait));
            // (whose windows are in it: asked before and after, as one can
            // come or go meanwhile)
            let before = on_screen::apps_now(&output);
            let (img, at) = capture(&output, pointer);
            let apps = on_screen::both(before, on_screen::apps_now(&output));
            to(Cm::Captured(gen, img.map(Arc::new), at, apps));
        });
    }

    /// Put away: played back out, then hidden (the shell's select changed)
    pub fn close(&mut self, st: &mut State) {
        if !self.open {
            return;
        }
        self.open = false;
        self.stop_ai();
        self.gen += 1;
        self.hide_gen += 1;
        if let Some(w) = &self.win {
            w.ui.set_nice(false);
        }
        self.later.stop();
        let Some(w) = &self.win else { return };
        // (its translation read aloud goes with it)
        if w.ui.get_tr_speaking() || w.ui.get_speaking() {
            crate::shell::ask("tts.stop", json!(["close"]));
        }
        w.ui.set_open(false);
        w.ui.set_busy(false);
        w.surface.layer.set_keyboard_interactivity(KeyboardInteractivity::None);
        // (clicks go through while it plays out)
        st.set_input_region(&w.surface, Some(&[]));
        let (to, gen) = (to_part(st), self.hide_gen);
        self.hide.start(slint::TimerMode::SingleShot, Duration::from_millis(EXIT_MS), move || to(Cm::Hide(gen)));
    }

    /// Esc, a right click, close: put away, and the shell stops selecting
    fn dismiss(&mut self, st: &mut State) {
        if self.open {
            self.close(st);
            crate::shell::ask("screen.cancel", json!([]));
        }
    }

    fn set_status(&self, text: &str, error: bool) {
        if let Some(w) = &self.win {
            w.ui.set_status(text.into());
            w.ui.set_status_error(error);
            let ask = matches!(self.status_fix, Fix::SendToGoogle | Fix::SendToCloud | Fix::AskCloud);
            w.ui.set_status_action(if error || ask { self.status_fix.label() } else { "" }.into());
            w.ui.set_status_action2(if matches!(self.status_fix, Fix::SendToCloud | Fix::AskCloud) { cloud_ask::prompt(Feature::Circle, "", "").not_now } else { "" }.into());
        }
    }

    fn stop_ai(&mut self) {
        self.ai_gen = 0;
        self.cancel.store(0, Ordering::SeqCst);
    }

    fn sync_answer(&self, state: i32) {
        let Some(w) = &self.win else { return };
        w.ui.set_card(true);
        w.ui.set_card_question(self.asked.shown.as_str().into());
        w.ui.set_answer(self.answer.as_str().into());
        w.ui.set_answer_state(state);
        w.ui.set_answer_action(if state == 3 { self.answer_fix.label() } else { "" }.into());
        w.ui.set_model_name(self.model.name.as_str().into());
        w.ui.set_busy(state <= 1);
    }

    fn fail(&mut self, text: &str, fix: Fix) {
        self.ai_gen = 0;
        self.answer = text.to_string();
        self.answer_fix = fix;
        self.sync_answer(3);
    }

    /// Ask the person's model about the circled picture
    fn ask(&mut self, st: &mut State, a: Asked) {
        let cfg = st.shell.cfg.clone();
        let m = selected(&cfg);
        let said_yes = std::mem::take(&mut self.cloud_yes);
        // (off this computer: never with a private app in the area; else the
        // one question first, "Send to <model>?", unless Circle to Search's
        // "Don't ask again" is on: cloud_ask.rs. Asked before anything on the
        // card changes: Not now leaves the last answer as it was, 24 Dec)
        let kept = kept_here(&cfg, &self.apps, self.sel);
        let leaves = m.configured() && m.vision && cloud_ask::leaves(&m, &crate::services::ai::ollama::base(&cfg));
        if leaves && kept.is_none() && cloud_ask::needs_ask(&cfg, Feature::Circle, &m, said_yes) {
            self.waiting = Some(a);
            self.status_fix = Fix::AskCloud;
            return self.set_status(&cloud_ask::question(&m.name), false);
        }
        self.stop_ai();
        self.asked = a.clone();
        self.answer.clear();
        self.raw.clear();
        self.answer_fix = Fix::None;
        self.ai_private = kept.is_some();
        self.model = m.clone();
        if let Some(w) = &self.win {
            w.ui.set_question("".into());
        }
        if !m.configured() {
            // (translate-shell sends the text to Google)
            if a.translate && kept.is_none() && self.translate_without_ai(st) {
                return;
            }
            self.model = Model::none();
            return self.fail("Set up AI in Settings → AI to ask about what you circle.", Fix::Settings);
        }
        if !m.vision {
            return self.fail(&format!("{} can't read pictures. Choose a model that can, such as Claude or Gemini, in Settings → AI.", m.name), Fix::Settings);
        }
        if let Some(why) = kept.filter(|_| leaves) {
            return self.fail(why, Fix::None);
        }
        let Some(crop) = &self.crop else { return };
        self.sync_answer(0);
        self.cancel = Arc::new(AtomicU64::new(0));
        self.ai_next += 1;
        self.ai_gen = self.ai_next;
        let gen = self.ai_gen;
        self.cancel.store(gen, Ordering::SeqCst);
        let cancel = self.cancel.clone();
        let cached = st.shell.get::<Keys>().cloned();
        let (to, b64, prompt_text) = (to_part(st), crop.b64.clone(), a.prompt.clone());
        // (on a thread: a credential not read yet is looked up in the keyring)
        std::thread::spawn(move || {
            let cred = models::credential_provider(&m);
            let mut ks = cached.unwrap_or_default();
            if m.auth != "none" && !ks.has(&cred, &m.key) {
                let mut slots: Vec<String> = crate::services::ai::keys::SLOTS.iter().map(|s| s.to_string()).collect();
                slots.push(m.key.clone());
                ks.merge(Keys::load(&slots));
            }
            if m.auth != "none" && !ks.has(&cred, &m.key) {
                let why = format!("Add your {} {} in Settings → AI, then try again.", models::provider_name(&m.provider), models::credential_label(&m).to_lowercase());
                return to(Cm::AiFailed(gen, why, Fix::Settings));
            }
            let opts = Opts { system: prompt::system(&cfg["ai"], true), max_tokens: Some(1024), thinking: Some(false), effort: Some("low".into()) };
            let turns = [json!({"role": "user", "text": prompt_text, "images": [{"data": b64, "mediaType": "image/jpeg"}]})];
            match models::build_request(&m, &turns, &opts, &Settings::from(&cfg["ai"]), &ks.get(&cred, &m.key)) {
                Ok(req) => {
                    let t = to.clone();
                    stream(req, models::protocol(&m).to_string(), gen, cancel, move |e| t(Cm::Ai(e)));
                }
                Err(e) => to(Cm::AiFailed(gen, e, Fix::Settings)),
            }
        });
    }

    /// Translate with no model set up: tesseract, then translate-shell (as the
    /// screen's Translate); false when either is missing
    fn translate_without_ai(&mut self, st: &mut State) -> bool {
        // (looked up on $PATH here: no shell started on the UI thread)
        let Some(crop) = &self.crop else { return false };
        if !crate::util::on_path("tesseract") || !crate::util::on_path("trans") {
            return false;
        }
        self.model = Model { name: "Translate".into(), ..Model::none() };
        self.sync_answer(0);
        let target = lt::target(&st.shell.cfg);
        let (to, gen, path, langs) = (to_part(st), self.gen, crop.path.clone(), self.langs.clone());
        std::thread::spawn(move || {
            let src = Command::new("tesseract").args([&path, "stdout", "-l", &langs]).stdin(Stdio::null()).stderr(Stdio::null()).output();
            let src = src.ok().map(|o| String::from_utf8_lossy(&o.stdout).split_whitespace().collect::<Vec<_>>().join(" ")).unwrap_or_default();
            if src.is_empty() {
                return to(Cm::Translated(gen, Err("No text found in the circled area. Circle a larger area with clearer text.".into())));
            }
            let out = Command::new("timeout").args(["30", "trans", "-brief", "-no-ansi", "-t", &target, "--", &src]).stdin(Stdio::null()).stderr(Stdio::null()).output();
            let r = match out {
                Ok(o) if o.status.success() && !o.stdout.is_empty() => Ok(String::from_utf8_lossy(&o.stdout).trim().to_string()),
                _ => Err("Couldn't translate. Check your internet connection, then try again.".to_string()),
            };
            to(Cm::Translated(gen, r));
        });
        true
    }

    /// Something was done with what's circled (true), or it's circled anew
    fn set_used(&mut self, used: bool) {
        self.used = used;
        if let Some(w) = &self.win {
            w.ui.set_can_search(enter_searches(self.no_web, used));
        }
    }

    fn chip(&mut self, st: &mut State, i: i32, b: &Bridge) {
        if self.crop.is_none() {
            if self.cropping {
                self.pending = Some(Cm::Chip(i));
            }
            return;
        }
        // (the chip shown at i: "Search the web" may be hidden)
        let Some(&i) = shown_chips(!self.no_web).get(i.max(0) as usize) else { return };
        if i != 1 {
            self.set_used(true);
        }
        match i {
            0 => self.ask(st, Asked { shown: "What is this?".into(), prompt: CIRCLE_QUESTION.into(), translate: false }),
            1 => self.lens(st),
            2 => self.copy_text(st, b),
            3 => self.translate(st, b),
            _ => {}
        }
    }

    /// Search the web: in tessera-web, Tessera's quick-look browser, as the
    /// film shows it (web_search), while links open there (Settings →
    /// Default apps) and it's installed; else the browser uploads the
    /// picture to Lens (lens-upload.py), as before
    fn lens(&mut self, st: &mut State) {
        if self.crop.is_none() || self.chips[1].0 || self.web {
            return;
        }
        // (a private app's never does, whatever was said before: 24 Dec)
        if let Some(why) = kept_here(&st.shell.cfg, &self.apps, self.sel) {
            self.status_fix = Fix::None;
            return self.set_status(why, true);
        }
        // (the picture leaves the computer: asked once, remembered)
        if !self.lens_ok && !lens_accepted(&st.shell.cfg) {
            self.status_fix = Fix::SendToGoogle;
            self.set_status(LENS_NOTICE, false);
            return;
        }
        self.chips[1] = (true, false);
        self.sync_chips();
        self.status_fix = Fix::None;
        self.set_status("", false);
        if crate::weblink::links_in_tessera(&st.shell.cfg) && crate::weblink::bin().is_some() {
            return self.web_search(st);
        }
        self.lens_upload(st);
    }

    /// Search the web in tessera-web: the circled area lifts off a dimmer
    /// screen, a window grows round it to where tessera-web opens (about
    /// 66% × 70% of the screen, centred), and the picture settles where the
    /// address pill's thumbnail will be (circle.slint). Meanwhile
    /// `tessera-web --at X,Y,W,H --lens PICTURE` starts under the overlay
    /// (it does Lens's upload in its own session), and once its window has
    /// opened (Hyprland's openwindow, class tessera-web) and the animation
    /// has played, the overlay fades out onto it. Started at once, not at
    /// the animation's end: WebKit's start then overlaps it, and nothing of
    /// it shows until the overlay goes. Not started, or no window within
    /// WEB_TIMEOUT: the browser opens Lens instead (lens_upload)
    fn web_search(&mut self, st: &mut State) {
        let Some(crop) = &self.crop else { return };
        let Some(w) = &self.win else { return };
        let ui = &w.ui;
        let (sw, sh) = {
            let d = self.drag.borrow();
            (d.w, d.h)
        };
        let win = web_window(sw, sh);
        let slot = web_slot(win);
        ui.set_web_x(win.x);
        ui.set_web_y(win.y);
        ui.set_web_w(win.w);
        ui.set_web_h(win.h);
        ui.set_web_bar_h(WEB_BAR_H);
        ui.set_web_btn_x(web_bar::PAD_X as f32);
        ui.set_web_btn_w(web_bar::BUTTON as f32);
        ui.set_web_btn_step((web_bar::BUTTON + web_bar::SPACING) as f32);
        ui.set_web_pill_x(web_bar::PILL_X as f32);
        ui.set_web_pill_y(web_bar::PILL_Y as f32);
        ui.set_web_pill_h(web_bar::PILL_H as f32);
        ui.set_web_pill_gap(web_bar::PILL_GAP as f32);
        ui.set_slot_r(web_bar::THUMB_RADIUS as f32);
        ui.set_slot_x(slot.x);
        ui.set_slot_y(slot.y);
        ui.set_slot_w(slot.w);
        ui.set_slot_h(slot.h);
        ui.set_web(true);
        self.web = true;
        self.web_open = false;
        self.web_played = false;
        let gen = self.gen;
        {
            let to = to_part(st);
            self.later.start(slint::TimerMode::SingleShot, Duration::from_millis(web_anim_ms(st.shell.look.reduce_motion)), move || to(Cm::WebPlayed(gen)));
        }
        // (a copy of the picture for tessera-web: the circle's own goes when
        // it closes; this one when tessera-web ends. "shot-circle-…": a day
        // on, a copy left by a crash goes with the others, cut's prune_old)
        let (to, src, output) = (to_part(st), crop.path.clone(), self.screen.clone());
        std::thread::spawn(move || {
            let pic = std::path::Path::new(&src).with_file_name(format!("shot-circle-lens-{}.jpg", crate::util::now_ms()));
            if std::fs::copy(&src, &pic).is_err() {
                return to(Cm::Web(gen, false));
            }
            let (ox, oy) = monitor_origin(&output);
            let args = vec!["--at".to_string(), crate::weblink::rect_arg(win.x + ox, win.y + oy, win.w, win.h), "--lens".into(), pic.to_string_lossy().into_owned()];
            // (the event socket first: the window's openwindow can't be missed)
            let events = crate::weblink::hypr_events();
            let mut child = match crate::weblink::spawn(&args) {
                Ok(c) => c,
                Err(e) => {
                    eprintln!("tessera-ui: circle to search: tessera-web didn't start ({e}): Lens in the browser");
                    let _ = std::fs::remove_file(&pic);
                    return to(Cm::Web(gen, false));
                }
            };
            match crate::weblink::wait_window(events, &mut child, crate::weblink::CLASS, WEB_TIMEOUT) {
                crate::weblink::Shown::Opened => {
                    to(Cm::Web(gen, true));
                    let _ = child.wait();
                }
                shown => {
                    eprintln!("tessera-ui: circle to search: tessera-web's window didn't open ({shown:?}): Lens in the browser");
                    if shown == crate::weblink::Shown::TimedOut {
                        let _ = child.kill();
                    }
                    let _ = child.wait();
                    to(Cm::Web(gen, false));
                }
            }
            let _ = std::fs::remove_file(&pic);
        });
    }

    /// Search the web, both done: the window is there and the animation has
    /// played; the overlay fades out onto tessera-web
    fn web_settle(&mut self, st: &mut State) {
        if !(self.web && self.web_open && self.web_played) {
            return;
        }
        self.chips[1] = (false, true);
        self.sync_chips();
        self.dismiss(st);
    }

    /// Search the web put back: the overlay's own window gone, the bar back
    fn web_reset(&mut self) {
        self.web = false;
        self.web_open = false;
        self.web_played = false;
        if let Some(w) = &self.win {
            w.ui.set_web(false);
        }
    }

    /// Search the web in the browser: it uploads the picture to Lens
    /// (lens-upload.py: a one-time 127.0.0.1 page, so the upload and the
    /// results share the browser's session)
    fn lens_upload(&mut self, st: &mut State) {
        let Some(crop) = &self.crop else { return };
        self.chips[1] = (true, false);
        self.sync_chips();
        let (to, gen, path) = (to_part(st), self.gen, crop.path.clone());
        let script = crate::util::asset("shell/assets/scripts/lens-upload.py").map(|p| p.to_string_lossy().into_owned()).unwrap_or_default();
        std::thread::spawn(move || {
            let out = Command::new("python3").args(["-I", &script, &path]).stdin(Stdio::null()).stderr(Stdio::null()).output();
            let r = match out {
                Ok(o) => serde_json::from_slice::<Value>(&o.stdout).unwrap_or(json!({"ok": false})),
                Err(_) => json!({"ok": false, "error": "Couldn't start the search. Make sure python3 is installed, then try again."}),
            };
            to(Cm::Lens(gen, r));
        });
    }

    fn lens_done(&mut self, st: &mut State, r: Value) {
        let url = r["url"].as_str().unwrap_or("").trim().to_string();
        let ok_url = url.starts_with("http://127.0.0.1:") || url.starts_with("https://");
        if r["ok"] == true && ok_url {
            self.chips[1] = (false, true);
            self.sync_chips();
            // (your browser itself: this page uploads from the browser's
            // session; tessera-web is unwanted or couldn't start here)
            crate::weblink::xdg_open(&url);
            // (the results open in the browser: out of its way)
            self.dismiss(st);
        } else if r["fallback"] == true {
            // (Lens changed how it takes pictures: paste it there instead)
            if let Some(c) = &self.crop {
                if let Ok(bytes) = std::fs::read(&c.path) {
                    crate::util::pipe_to(&["wl-copy", "--type", "image/jpeg"], bytes);
                }
            }
            crate::weblink::xdg_open("https://lens.google.com/");
            self.chips[1] = (false, true);
            self.sync_chips();
            self.status_fix = Fix::None;
            self.set_status("Lens opened in your browser. Paste the picture there with Ctrl+V: it's on the clipboard.", false);
        } else {
            self.chips[1] = (false, false);
            self.sync_chips();
            self.status_fix = Fix::Retry;
            self.status_lens = true;
            self.status_tr = false;
            let why = r["error"].as_str().filter(|e| !e.is_empty()).unwrap_or("Lens didn't answer. Check your internet connection, then try again.");
            self.set_status(why, true);
        }
    }

    /// Translate (Live Translate): Live Text reads the circled area (the
    /// shell's livetext.read; its answer comes to live_done)
    fn translate(&mut self, st: &mut State, b: &Bridge) {
        if self.crop.is_none() || self.chips[3].0 {
            return;
        }
        if !b.ocr.available {
            // (no Tesseract: a model that reads pictures translates it whole, in the card)
            let m = selected(&st.shell.cfg);
            if m.configured() && m.vision {
                let lang = lt::language_name(&lt::target(&st.shell.cfg));
                let prompt = format!("Translate the text in this picture into {lang}. Reply with the translation only.");
                return self.ask(st, Asked { shown: format!("Translate into {lang}"), prompt, translate: true });
            }
            self.status_fix = if b.ocr.installing { Fix::None } else { Fix::Install };
            let why = if b.ocr.installing { "Tesseract is being installed. Try again in a moment." } else { "Translating needs Tesseract to read the text, which isn't installed." };
            return self.set_status(why, true);
        }
        let path = self.crop.as_ref().map(|c| c.path.clone()).unwrap_or_default();
        self.tr_reset();
        self.chips[3] = (true, false);
        self.sync_chips();
        self.status_fix = Fix::None;
        self.set_status("", false);
        let rev = format!("circle-{}", self.gen);
        self.tr_key = super::livetext::key_of(&path, &rev);
        crate::shell::ask("livetext.read", json!([path, rev]));
    }

    /// Live Text's answer for a picture: true when it was Translate's
    pub fn live_done(&mut self, st: &mut State, key: &str, r: &Value) -> bool {
        if self.tr_key.is_empty() || key != self.tr_key {
            return false;
        }
        self.tr_key.clear();
        let fail = |c: &mut Self, why: &str, fix: Fix| {
            c.chips[3] = (false, false);
            c.sync_chips();
            c.status_fix = fix;
            c.status_tr = fix == Fix::Retry;
            c.set_status(why, true);
        };
        let page = (r["width"].as_f64().unwrap_or(0.0) as f32, r["height"].as_f64().unwrap_or(0.0) as f32);
        let words: Vec<super::livetext::Word> = r["words"].as_array().map(|a| a.iter().filter_map(super::livetext::Word::from_json).collect()).unwrap_or_default();
        let blocks = tr::group(&words, page);
        match r["status"].as_str().unwrap_or("error") {
            "missing" => {
                fail(self, "Translating needs Tesseract to read the text, which isn't installed.", Fix::Install);
                return true;
            }
            "ready" if !blocks.is_empty() => {}
            "ready" | "none" => {
                fail(self, "No text found in the circled area. Circle a larger area with clearer text.", Fix::None);
                return true;
            }
            _ => {
                fail(self, "Couldn't read the text. Make sure Tesseract and its language data are installed, then try again.", Fix::Retry);
                return true;
            }
        }
        let Some(crop) = &self.crop else { return true };
        let (to, gen, path, cfg) = (to_part(st), self.gen, crop.path.clone(), st.shell.cfg.clone());
        let private = kept_here(&cfg, &self.apps, self.sel).is_some();
        // (on a thread: Ollama is asked what it has, the picture read for its colours)
        std::thread::spawn(move || {
            // (resolve asks by app: one that's always private stands for any)
            let route = lt::resolve(&cfg, if private { tessera_core::services::ai::private::ALWAYS_PRIVATE[0] } else { "" });
            let mut blocks = blocks;
            if let Ok(img) = image::open(&path) {
                let img = img.to_rgba8();
                for b in &mut blocks {
                    b.bg = tr::behind(&img, b);
                    b.fg = tr::ink_for(b.bg);
                }
            } else {
                for b in &mut blocks {
                    b.bg = [255, 255, 255];
                    b.fg = tr::ink_for(b.bg);
                }
            }
            to(Cm::TrRoute(gen, blocks, route, private));
        });
        true
    }

    /// Translate: the paragraphs go to the route (asked first, when it's the cloud)
    fn tr_routed(&mut self, st: &mut State, blocks: Vec<tr::Block>, route: Route, private: bool) {
        self.tr_blocks = blocks;
        self.tr_route = Some(route.clone());
        self.chips[3] = (false, false);
        self.sync_chips();
        if route == Route::None {
            self.status_fix = Fix::Settings;
            self.status_tr = false;
            let why = if private {
                "A private app may be in this area, so its text stays on this computer. Install Ollama and a model to translate it here."
            } else {
                "Translating needs a model. Set one up in Settings → AI, or install Ollama to translate on this computer."
            };
            return self.set_status(why, true);
        }
        if lt::needs_ask(&st.shell.cfg, Feature::CircleTranslate, &route, false) {
            self.status_fix = Fix::SendToCloud;
            return self.set_status(&route.ask(), false);
        }
        self.tr_go(st);
    }

    /// Translate: send the paragraphs
    fn tr_go(&mut self, st: &mut State) {
        let Some(route) = self.tr_route.clone() else { return };
        self.chips[3] = (true, false);
        self.sync_chips();
        self.status_fix = Fix::None;
        self.set_status("", false);
        if let Some(w) = &self.win {
            w.ui.set_busy(true);
        }
        let texts: Vec<String> = self.tr_blocks.iter().map(|b| b.text.clone()).collect();
        let (to, gen, cfg) = (to_part(st), self.gen, st.shell.cfg.clone());
        std::thread::spawn(move || {
            let target = lt::target(&cfg);
            to(Cm::TrDone(gen, lt::run(&route, &texts, &target, &cfg)));
        });
    }

    /// Translate over: nothing laid over the picture
    fn tr_reset(&mut self) {
        self.tr_key.clear();
        self.tr_blocks.clear();
        self.tr_out.clear();
        self.tr_route = None;
        self.tr_show = false;
        self.status_tr = false;
        if let Some(w) = &self.win {
            w.ui.set_tr_blocks(ModelRc::default());
            w.ui.set_tr_on(false);
            w.ui.set_tr_show(false);
        }
    }

    /// The translation into the window: laid over the circled area
    fn sync_tr(&self, cfg: &Value) {
        let Some(w) = &self.win else { return };
        let c = |p: [u8; 3]| slint::Color::from_rgb_u8(p[0], p[1], p[2]);
        let v: Vec<ui::CsTrBlock> = self
            .tr_blocks
            .iter()
            .zip(&self.tr_out)
            .map(|(b, t)| {
                let (x, y, bw, bh, size) = tr::layout(b, t, self.sel.w, self.sel.h);
                ui::CsTrBlock { x, y, w: bw, h: bh, size, text: t.as_str().into(), bg: c(b.bg), fg: c(b.fg) }
            })
            .collect();
        w.ui.set_tr_blocks(ModelRc::new(VecModel::from(v)));
        w.ui.set_tr_show(self.tr_show);
        w.ui.set_tr_on(!self.tr_out.is_empty());
        let credit = self.tr_route.as_ref().map(Route::credit).unwrap_or_default();
        w.ui.set_tr_note(format!("Translated into {} {credit}", lt::language_name(&lt::target(cfg))).trim().into());
    }

    /// Copy text: tesseract reads the circled area, if it's installed
    fn copy_text(&mut self, st: &mut State, b: &Bridge) {
        let Some(crop) = &self.crop else { return };
        if self.chips[2].0 {
            return;
        }
        if !b.ocr.available {
            self.status_fix = if b.ocr.installing { Fix::None } else { Fix::Install };
            self.status_lens = false;
            self.status_tr = false;
            let why = if b.ocr.installing { "Tesseract is being installed. Try again in a moment." } else { "Copying text needs Tesseract, which isn't installed." };
            return self.set_status(why, true);
        }
        self.chips[2] = (true, false);
        self.sync_chips();
        self.status_fix = Fix::None;
        self.set_status("", false);
        let (to, gen, path, langs) = (to_part(st), self.gen, crop.path.clone(), self.langs.clone());
        std::thread::spawn(move || {
            let out = Command::new("tesseract").args([&path, "stdout", "-l", &langs]).stdin(Stdio::null()).stderr(Stdio::null()).output();
            let r = match out {
                Ok(o) if o.status.success() => Ok(String::from_utf8_lossy(&o.stdout).trim().to_string()),
                _ => Err("Couldn't read the text. Make sure Tesseract and its English data (tesseract-data-eng) are installed.".to_string()),
            };
            to(Cm::Text(gen, r));
        });
    }

    /// What's read aloud now (host tts.rs's `tts.key`): the translation's Read shows Stop
    pub fn tts_key(&mut self, key: &str) {
        if let Some(w) = &self.win {
            w.ui.set_tr_speaking(key == "circle-translation");
            w.ui.set_speaking(key == "circle");
        }
    }

    pub fn message(&mut self, st: &mut State, m: Cm, b: &Bridge) {
        self.langs = if b.ocr_langs.is_empty() { "eng".into() } else { b.ocr_langs.clone() };
        match m {
            Cm::Captured(gen, img, at, apps) => {
                if gen != self.gen || !self.open {
                    return;
                }
                let Some(w) = &self.win else { return };
                if let Some((x, y)) = at {
                    w.ui.set_ox(x);
                    w.ui.set_oy(y);
                }
                if img.is_none() {
                    w.ui.set_hint("Couldn't take a picture of the screen. Make sure grim is installed, then try again.".into());
                }
                // (the screen held still: its picture under everything)
                if let Some(i) = &img {
                    w.ui.set_frozen(slint::Image::from_rgba8(SharedPixelBuffer::clone_from_slice(i.as_raw(), i.width(), i.height())));
                }
                self.shot = img;
                self.apps = apps;
                w.ui.set_open(true);
                self.start_fx(st);
            }
            Cm::Windows(gen, list) => {
                if gen == self.gen && self.open {
                    self.drag.borrow_mut().windows = list;
                }
            }
            Cm::Restart => {
                if !self.open {
                    return;
                }
                self.gen += 1;
                self.stop_ai();
                self.tr_reset();
                self.crop = None;
                self.cropping = false;
                self.pending = None;
                self.chips = Default::default();
                self.sync_chips();
                self.status_fix = Fix::None;
                self.set_status("", false);
                if let Some(w) = &self.win {
                    w.ui.set_busy(false);
                    w.ui.set_card(false);
                }
            }
            Cm::Chosen(r) => {
                if !self.open {
                    return;
                }
                self.gen += 1;
                self.set_used(false);
                self.stop_ai();
                self.tr_reset();
                self.sel = r;
                self.crop = None;
                self.chips = Default::default();
                self.sync_chips();
                self.status_fix = Fix::None;
                self.set_status("", false);
                if let Some(w) = &self.win {
                    w.ui.set_thumb(slint::Image::default());
                    w.ui.set_card(false);
                    w.ui.set_busy(false);
                    w.ui.invoke_focus_field();
                }
                let Some(img) = self.shot.clone() else {
                    self.status_fix = Fix::None;
                    return self.set_status("Couldn't take a picture of the screen. Make sure grim is installed, then try again.", true);
                };
                self.cropping = true;
                let (to, gen, lw) = (to_part(st), self.gen, self.drag.borrow().w);
                std::thread::spawn(move || to(Cm::Cropped(gen, cut(&img, r, lw))));
            }
            Cm::Cropped(gen, r) => {
                if gen != self.gen {
                    return;
                }
                self.cropping = false;
                match r {
                    Ok(c) => {
                        if let Some(w) = &self.win {
                            let (tw, th, px) = &c.thumb;
                            w.ui.set_thumb(slint::Image::from_rgba8(SharedPixelBuffer::clone_from_slice(px, *tw, *th)));
                        }
                        self.crop = Some(c);
                        // the tour's Circle to Search task (host shell tour.rs):
                        // a circle drawn is that task done; a badge says so
                        let tour = st.shell.get::<tessera_core::services::bridge::ShellState>().is_some_and(|s| s.str("tour.stage") == "task" && s.str("tour.task") == "circle");
                        if tour {
                            tessera_core::shell::ask("tour.event", serde_json::json!(["circled"]));
                        }
                        if let Some(w) = &self.win {
                            w.ui.set_nice(tour);
                        }
                        if let Some(p) = self.pending.take() {
                            self.message(st, p, b);
                        } else if self.search_first {
                            self.lens(st);
                        }
                    }
                    Err(e) => {
                        eprintln!("tessera-ui: circle to search: couldn't keep the picture: {e}");
                        self.status_fix = Fix::None;
                        self.set_status("Couldn't keep the circled picture. Free some space in the runtime folder, then circle again.", true);
                    }
                }
            }
            Cm::Dismiss => self.dismiss(st),
            Cm::Chip(i) => self.chip(st, i, b),
            Cm::Ask(q) => {
                let q = q.trim().to_string();
                // (nothing typed: searched for on the web)
                if q.is_empty() && !enter_searches(self.no_web, self.used) {
                    return;
                }
                if self.crop.is_none() {
                    if self.cropping {
                        self.pending = Some(Cm::Ask(q));
                    }
                    return;
                }
                if q.is_empty() {
                    return self.lens(st);
                }
                self.set_used(true);
                self.ask(st, Asked { shown: q.clone(), prompt: q, translate: false });
            }
            Cm::StatusAct => match self.status_fix {
                Fix::Retry if self.status_tr => self.translate(st, b),
                Fix::Retry if self.status_lens => self.lens(st),
                Fix::Retry => self.copy_text(st, b),
                Fix::Install => {
                    crate::shell::ask("livetext.install", json!([]));
                    self.status_fix = Fix::None;
                    self.set_status("Installing Tesseract with Software Update…", false);
                }
                Fix::Settings => self.open_settings(st),
                Fix::SendToGoogle => {
                    self.lens_ok = true;
                    tessera_core::cfgfile::set_config("circle.lensAccepted", json!(true));
                    self.status_fix = Fix::None;
                    self.set_status("", false);
                    self.lens(st);
                }
                Fix::SendToCloud => self.tr_go(st),
                Fix::AskCloud => {
                    self.status_fix = Fix::None;
                    self.set_status("", false);
                    if let Some(a) = self.waiting.take() {
                        self.cloud_yes = true;
                        self.ask(st, a);
                    }
                }
                Fix::None => {}
            },
            Cm::StatusAct2 => {
                // (Not now: nothing is sent)
                if matches!(self.status_fix, Fix::SendToCloud | Fix::AskCloud) {
                    self.waiting = None; // (one typed is still in the field)
                    self.status_fix = Fix::None;
                    self.set_status("", false);
                }
            }
            Cm::TrRoute(gen, blocks, route, private) => {
                if gen == self.gen && self.open {
                    self.tr_routed(st, blocks, route, private);
                }
            }
            Cm::TrDone(gen, r) => {
                if gen != self.gen {
                    return;
                }
                if let Some(w) = &self.win {
                    w.ui.set_busy(false);
                }
                match r {
                    Ok(v) => {
                        self.chips[3] = (false, true);
                        self.tr_out = v;
                        self.tr_show = true;
                        let cfg = st.shell.cfg.clone();
                        self.sync_tr(&cfg);
                    }
                    Err(e) => {
                        self.chips[3] = (false, false);
                        self.status_fix = Fix::Retry;
                        self.status_tr = true;
                        self.set_status(&e, true);
                    }
                }
                self.sync_chips();
            }
            Cm::TrToggle => {
                if !self.tr_out.is_empty() {
                    self.tr_show = !self.tr_show;
                    if let Some(w) = &self.win {
                        w.ui.set_tr_show(self.tr_show);
                    }
                }
            }
            Cm::TrCopy => {
                let texts: Vec<String> = if self.tr_show { self.tr_out.clone() } else { self.tr_blocks.iter().map(|b| b.text.clone()).collect() };
                let t = tr::copy_text(&texts);
                if !t.is_empty() {
                    crate::util::pipe_to(&["wl-copy"], t.clone().into_bytes());
                    self.status_fix = Fix::None;
                    self.set_status(&copied(&t), false);
                }
            }
            Cm::TrRead => {
                let texts: Vec<String> = if self.tr_show { self.tr_out.clone() } else { self.tr_blocks.iter().map(|b| b.text.clone()).collect() };
                let t = tr::copy_text(&texts);
                // (the translation in its language's voice; the original in the default one)
                let lang = if self.tr_show { lt::target(&st.shell.cfg) } else { String::new() };
                if !t.is_empty() {
                    crate::shell::ask("tts.toggle", json!(["circle-translation", t, "circle", lang]));
                }
            }
            Cm::AnswerAct => match self.answer_fix {
                Fix::Settings => self.open_settings(st),
                Fix::Retry => {
                    let a = self.asked.clone();
                    self.ask(st, a);
                }
                _ => {}
            },
            Cm::CopyAnswer => {
                if !self.answer.is_empty() {
                    crate::util::pipe_to(&["wl-copy"], self.answer.clone().into_bytes());
                }
            }
            // (the answer card's, as on every surface: tessera_core assistant_ui)
            Cm::CardAct(w) => {
                use tessera_core::assistant_ui as au;
                match w.as_str() {
                    "speak" if !self.answer.is_empty() => tessera_core::shell::ask(au::TTS_SPEAK, serde_json::json!([self.answer, "circle"])),
                    "stopSpeaking" => tessera_core::shell::ask(au::TTS_STOP, serde_json::json!(["button"])),
                    "newChat" => tessera_core::shell::ask("assistant.newChat", serde_json::json!([])),
                    _ => {}
                }
            }
            Cm::Continue => {
                if self.answer.is_empty() {
                    return;
                }
                // (the chat's next message can go to a cloud model, picture and all)
                if self.ai_private {
                    self.status_fix = Fix::None;
                    return self.set_status("A private app may be in this area, so its picture and answer aren't put in the chat.", true);
                }
                // (the chat keeps the picture: taken out of the crop, so it
                // isn't removed when the circle closes)
                let path = self.crop.as_mut().map(|c| std::mem::take(&mut c.path)).unwrap_or_default();
                crate::shell::ask("ai.continueCircle", json!([self.asked.shown, self.raw.clone(), path, self.screen]));
                self.dismiss(st);
            }
            Cm::Ai(Event::Update { gen, text, .. }) => {
                if gen != self.ai_gen || gen == 0 {
                    return;
                }
                self.raw = text.clone();
                self.answer = plain(&text);
                self.sync_answer(1);
            }
            Cm::Ai(Event::Done { gen, status, parser, body }) => {
                if gen != self.ai_gen || gen == 0 {
                    return;
                }
                self.ai_gen = 0;
                self.raw = parser.text.clone();
                if status == 200 && parser.error.is_empty() && parser.stop_reason != "refusal" && !parser.text.trim().is_empty() {
                    self.answer = plain(&parser.text);
                    self.answer_fix = Fix::None;
                    // (into the one thread, tagged: the sidebar shows it, and
                    // Continue there only adds the picture)
                    if !self.ai_private {
                        crate::shell::ask("ai.append", json!(["circle", self.asked.shown, parser.text, self.model.name]));
                    }
                    return self.sync_answer(2);
                }
                let mut c = Chat::default();
                c.model = self.model.clone();
                let p = models::provider_name(&self.model.provider);
                let (why, fix) = match status {
                    // (offline, or the endpoint is down)
                    0 => (format!("Couldn't reach {p}. You may be offline: check your internet connection{}, then try again.", if self.model.provider == "ollama" { " or that Ollama is running" } else { "" }), Fix::Retry),
                    401 | 403 | 404 => (c.error_text(status, &body), Fix::Settings),
                    200 if parser.stop_reason == "refusal" => ("This can't be answered here. Try asking another way.".into(), Fix::None),
                    200 if !parser.error.is_empty() => (parser.error.clone(), Fix::Retry),
                    200 => ("No answer came back. Try again.".into(), Fix::Retry),
                    s => (c.error_text(s, &body), Fix::Retry),
                };
                self.raw.clear();
                self.fail(&why, fix);
            }
            Cm::AiFailed(gen, why, fix) => {
                if gen == self.ai_gen && gen != 0 {
                    self.fail(&why, fix);
                }
            }
            Cm::Lens(gen, r) => {
                if gen == self.gen {
                    self.lens_done(st, r);
                }
            }
            Cm::Web(gen, opened) => {
                if gen != self.gen || !self.open || !self.web {
                    return;
                }
                if opened {
                    self.web_open = true;
                    self.web_settle(st);
                } else {
                    // (no tessera-web after all: Lens in the browser, as before)
                    self.later.stop();
                    self.web_reset();
                    self.lens_upload(st);
                }
            }
            Cm::WebPlayed(gen) => {
                if gen != self.gen || !self.web {
                    return;
                }
                self.web_played = true;
                self.web_settle(st);
            }
            Cm::Text(gen, r) => {
                if gen != self.gen {
                    return;
                }
                self.chips[2] = (false, false);
                match r {
                    Ok(t) if !t.is_empty() => {
                        crate::util::pipe_to(&["wl-copy"], t.clone().into_bytes());
                        self.chips[2] = (false, true);
                        self.status_fix = Fix::None;
                        self.set_status(&copied(&t), false);
                    }
                    Ok(_) => {
                        self.status_fix = Fix::None;
                        self.set_status("No text found in the circled area. Circle a larger area with clearer text.", true);
                    }
                    Err(e) => {
                        self.status_fix = Fix::Retry;
                        self.status_lens = false;
                        self.status_tr = false;
                        self.set_status(&e, true);
                    }
                }
                self.sync_chips();
            }
            Cm::Translated(gen, r) => {
                if gen != self.gen {
                    return;
                }
                match r {
                    Ok(t) => {
                        self.raw = t.clone();
                        self.answer = t;
                        self.sync_answer(2);
                    }
                    Err(e) => self.fail(&e, Fix::Retry),
                }
            }
            Cm::Hide(gen) => {
                if gen != self.hide_gen || self.open {
                    return;
                }
                self.shot = None;
                self.crop = None;
                self.tr_reset();
                self.web_reset();
                if let Some(w) = &mut self.win {
                    w.surface.hide();
                    st.shell.glass.set(&w.output, NS, &[]);
                    w.glass_sent.clear();
                    w.ui.set_chosen(false);
                    w.ui.set_card(false);
                    w.ui.set_stroke("".into());
                    w.ui.set_stroke_mid("".into());
                    w.ui.set_stroke_head("".into());
                    w.ui.set_thumb(slint::Image::default());
                    w.ui.set_frozen(slint::Image::default());
                    w.ui.set_fx_soft(slint::Image::default());
                    w.ui.set_fx_dots(slint::Image::default());
                }
                self.stop_fx();
            }
        }
    }

    /// The edge light (unless it's the bands, which circle.slint draws),
    /// drawn on a thread of its own: a frame each 16 ms for its first two
    /// seconds, then each 50 ms while it breathes (twice as fast while the AI
    /// works); one still frame with Reduce motion. A frame waits until the
    /// last is on screen, and it stops when the window hides.
    fn start_fx(&mut self, st: &State) {
        self.stop_fx();
        let Some(w) = &self.win else { return };
        let style = super::edgefx::Style::chosen(st.shell.cfg["circle"]["glow"].as_str().unwrap_or(""));
        if style == super::edgefx::Style::Bands {
            return;
        }
        let ui = &w.ui;
        let mut fx = super::edgefx::Fx::default();
        let th = ui.global::<ui::Theme>();
        fx.palette(th.get_material().then(|| [th.get_m3_primary(), th.get_m3_tertiary(), th.get_m3_secondary(), th.get_m3_primary().mix(&th.get_m3_tertiary(), 0.5)]));
        let (ww, hh) = {
            let d = self.drag.borrow();
            (d.w, d.h)
        };
        let (ox, oy) = (ui.get_ox(), ui.get_oy());
        let still = st.shell.look.reduce_motion;
        let run = Arc::new(FxRun::default());
        run.busy.store(ui.get_busy(), Ordering::Relaxed);
        self.fx_run = Some(run.clone());
        let weak = ui.as_weak();
        std::thread::spawn(move || {
            fx.setup(style, ww, hh, ox, oy);
            let (mut t, mut last) = (if still { 2.5f32 } else { 0.0 }, std::time::Instant::now());
            let mut drawn_calm = -1.0f32;
            while !run.stop.load(Ordering::Relaxed) {
                if !run.shown.swap(false, Ordering::AcqRel) && run.started.load(Ordering::Relaxed) {
                    std::thread::sleep(Duration::from_millis(4));
                    continue;
                }
                let calm = f32::from_bits(run.calm.load(Ordering::Relaxed)).clamp(0.0, 1.0);
                if still && run.started.load(Ordering::Relaxed) {
                    // (Reduce motion: one still frame, drawn again only when
                    // circling something draws the light in; the window's
                    // calm is read on its own thread)
                    let (w2, r2) = (weak.clone(), run.clone());
                    let _ = slint::invoke_from_event_loop(move || {
                        if let Some(ui) = w2.upgrade() {
                            r2.calm.store(ui.get_calm().to_bits(), Ordering::Relaxed);
                        } else {
                            // (its window is gone: so is the light)
                            r2.stop.store(true, Ordering::Relaxed);
                        }
                        r2.shown.store(true, Ordering::Release);
                    });
                    if (calm - drawn_calm).abs() < 0.01 {
                        std::thread::sleep(Duration::from_millis(100));
                        continue;
                    }
                }
                run.started.store(true, Ordering::Relaxed);
                drawn_calm = calm;
                let sp = super::edgefx::SPREAD * (1.0 + (super::edgefx::SPREAD_CHOSEN - 1.0) * calm);
                let (soft, dots) = fx.frame(t, sp);
                let (w2, r2) = (weak.clone(), run.clone());
                let _ = slint::invoke_from_event_loop(move || {
                    if r2.stop.load(Ordering::Relaxed) {
                        return;
                    }
                    if let Some(ui) = w2.upgrade() {
                        r2.busy.store(ui.get_busy(), Ordering::Relaxed);
                        r2.calm.store(ui.get_calm().to_bits(), Ordering::Relaxed);
                        ui.set_fx_soft(slint::Image::from_rgba8_premultiplied(soft));
                        if let Some(d) = dots {
                            ui.set_fx_dots(slint::Image::from_rgba8_premultiplied(d));
                        }
                    } else {
                        r2.stop.store(true, Ordering::Relaxed);
                    }
                    r2.shown.store(true, Ordering::Release);
                });
                if still {
                    continue;
                }
                let gap = if t > 2.0 { 50 } else { 16 };
                let spent = last.elapsed();
                if let Some(rest) = Duration::from_millis(gap).checked_sub(spent) {
                    std::thread::sleep(rest);
                }
                let now = std::time::Instant::now();
                let dt = now.duration_since(last).as_secs_f32().min(0.1);
                last = now;
                t += dt * if run.busy.load(Ordering::Relaxed) { 2.0 } else { 1.0 };
            }
        });
    }

    fn stop_fx(&mut self) {
        if let Some(r) = self.fx_run.take() {
            r.stop.store(true, Ordering::Relaxed);
        }
    }

    fn open_settings(&mut self, st: &mut State) {
        crate::shell::ask("panels.openSettings", json!(["ai", "Your models"]));
        self.dismiss(st);
    }

    pub fn look(&mut self, st: &mut State) {
        if let Some(w) = &mut self.win {
            st.shell.apply_theme(&w.ui.global::<ui::Theme>());
            Self::icons(&w.ui, st.shell.look.material);
            w.ui.set_reduce_motion(st.shell.look.reduce_motion);
            w.glass_sent.clear();
        }
        self.sync_chips();
    }

    pub fn output_removed(&mut self, st: &mut State, name: &str) {
        if self.win.as_ref().is_some_and(|w| w.output == name) {
            let was = self.open;
            self.open = false;
            self.stop_ai();
            // (the light's thread draws for this window: it ends with it)
            self.stop_fx();
            let w = self.win.take().unwrap();
            Glass::clear_now(&w.output, NS);
            st.drop_surface(&w.surface);
            if was {
                crate::shell::ask("screen.cancel", json!([]));
            }
        }
    }

    /// The glass under the bar and the card (Glass with the plugin), as they
    /// show: none once they've gone
    pub fn after_frame(&mut self, st: &mut State) {
        let kbd = st.keyboard_surface();
        let Some(w) = &mut self.win else { return };
        let f = kbd.as_ref().is_some_and(|k| Rc::ptr_eq(k, &w.surface));
        if let Some(a) = w.a11y.as_mut() {
            a.update(false, f);
        }
        if !w.surface.mapped.get() || !st.shell.plugin || st.shell.look.material {
            return;
        }
        let ui = &w.ui;
        let o = ui.get_bar_o();
        let mut shapes = Vec::new();
        if o > 0.0 && ui.get_chosen() {
            // (as the column grows from 96% round its middle)
            let s = 0.96 + 0.04 * o;
            let (bx, by, bw) = (ui.get_bar_x(), ui.get_bar_y(), ui.get_bar_w());
            let (cx, cy) = (bx + bw / 2.0, by + (ui.get_card_y() + ui.get_card_h() - by).max(ui.get_bar_h()) / 2.0);
            let sc = |x: f32, y: f32, w: f32, h: f32| (cx + (x - cx) * s, cy + (y - cy) * s, w * s, h * s);
            let r = ui.get_radius() * s;
            let (x, y, ww, hh) = sc(bx, by, bw, ui.get_bar_h());
            shapes.push(theme::glass_shape(&st.shell.look, x, y, ww, hh, r, o, 1.0));
            if ui.get_card() && ui.get_card_h() > 0.0 {
                let (x, y, ww, hh) = sc(bx, ui.get_card_y(), bw, ui.get_card_h());
                shapes.push(theme::glass_shape(&st.shell.look, x, y, ww, hh, r, o, 1.0));
            }
        }
        let output = w.output.clone();
        super::send_glass(st, &output, NS, &shapes, &mut w.glass_sent);
    }

    pub fn a11y(&mut self) -> Vec<&mut crate::a11y::A11y> {
        self.win.as_mut().and_then(|w| w.a11y.as_mut()).into_iter().collect()
    }

    pub fn quit(&mut self) {
        self.stop_fx();
        if let Some(w) = &self.win {
            Glass::clear_now(&w.output, NS);
        }
    }
}

fn theme_material(ui: &ui::CircleSearch) -> bool {
    ui.global::<ui::Theme>().get_material()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_empty_enter_searches_only_before_anything_was_asked() {
        assert!(enter_searches(false, false));
        assert!(!enter_searches(false, true)); // (Enter twice after a question)
        assert!(!enter_searches(true, false)); // (Settings: Search the web off)
    }

    #[test]
    fn the_web_chip_can_be_hidden_and_asks_first() {
        assert_eq!(shown_chips(true), vec![0, 1, 2, 3]);
        assert_eq!(shown_chips(false), vec![0, 2, 3]);
        assert!(web_search_on(&json!({})));
        assert!(!web_search_on(&json!({"circle": {"webSearch": false}})));
        assert!(!lens_accepted(&json!({})));
        assert!(lens_accepted(&json!({"circle": {"lensAccepted": true}})));
        assert_eq!(Fix::SendToGoogle.label(), "Send to Google");
        assert_eq!(Fix::SendToCloud.label(), "Send");
    }

    #[test]
    fn search_the_web_grows_to_tessera_webs_window() {
        // (about 66% × 70% of the screen, centred)
        let win = web_window(1920.0, 1080.0);
        assert_eq!(win, Rect::new(327.0, 162.0, 1267.0, 756.0));
        assert!((win.x * 2.0 + win.w - 1920.0).abs() <= 1.0 && (win.y * 2.0 + win.h - 1080.0).abs() <= 1.0);
        // (the picture settles exactly on tessera-web's thumbnail: x 130,
        // y 14 from the window's corner, 22 × 22, whatever its shape)
        assert_eq!(web_slot(win), Rect::new(win.x + 130.0, win.y + 14.0, 22.0, 22.0));
        assert_eq!(WEB_BAR_H, 50.0);
        assert_eq!(web_bar::THUMB_RADIUS, 6);
        // (the lift and the growth, then the fade; Reduce motion: no growth)
        assert_eq!(web_anim_ms(false), 1050);
        assert_eq!(web_anim_ms(true), 150);
        // (--at in Hyprland's layout: a second screen's origin added)
        assert_eq!(crate::weblink::rect_arg(win.x + 1920.0, win.y, win.w, win.h), "2247,162,1267,756");
    }

    #[test]
    fn answers_read_as_plain_text() {
        assert_eq!(plain("**A tram**\n\n- old\n- yellow\n# Head"), "A tram\n\n• old\n• yellow\nHead");
        assert_eq!(plain("```text\ncode\n```"), "code");
    }

    #[test]
    fn languages_and_counts() {
        assert_eq!(language("de"), "German");
        assert_eq!(language(""), "English");
        assert_eq!(language("xx"), "xx");
        assert_eq!(copied("one"), "Copied 1 word");
        assert_eq!(copied("a b  c"), "Copied 3 words");
        assert_eq!(base64(b"Man"), "TWFu");
        assert_eq!(base64(b"Ma"), "TWE=");
    }

    #[test]
    fn the_circled_area_is_cut_at_the_screens_scale() {
        // a 2× screen: 100×50 logical, 200×100 pixels; the right half red
        let mut img = image::RgbaImage::new(200, 100);
        for (x, _, p) in img.enumerate_pixels_mut() {
            *p = if x >= 100 { image::Rgba([255, 0, 0, 255]) } else { image::Rgba([0, 0, 255, 255]) };
        }
        let dir = std::env::temp_dir().join(format!("tessera-circle-test-{}", std::process::id()));
        std::env::set_var("XDG_RUNTIME_DIR", &dir);
        let c = cut(&img, Rect::new(50.0, 0.0, 50.0, 50.0), 100.0).unwrap();
        let back = image::load_from_memory(&std::fs::read(&c.path).unwrap()).unwrap().to_rgb8();
        assert_eq!(back.dimensions(), (100, 100));
        assert!(back.get_pixel(50, 50)[0] > 200 && back.get_pixel(50, 50)[2] < 60);
        assert_eq!(c.thumb.0.min(c.thumb.1), 96);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
