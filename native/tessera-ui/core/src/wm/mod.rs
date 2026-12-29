//! What the window-management surfaces share (overview, missioncontrol,
//! switcher, stagemanager, launchpad, tabs): app icons by window class, the
//! windows' pictures (services::capture), the wallpaper as a small picture,
//! glyphs as each look draws them, the spaces (spaces.rs) and the shell's
//! own actions they ask for.
//!
//! What only the QML shell does (Spaces' moves, Apps.show for a minimized
//! window, pinning to the dock, Stage Manager's stages, opening the App
//! Store) is asked with one call, `wm`, that RustUi.qml hands to
//! modules/overview/RustWindows.qml (`RustUi.wmCall`), which also tells the
//! surfaces what they show from the shell: the spaces' blocks and names,
//! whether the screen is locked, Stage Manager's waiting stages.

pub mod layouts; // (saved window layouts: layouts.json)
pub mod pins; // (pinned apps and saved spaces, in Search and the Overview)
pub mod setups; // (what's learned of where apps go: learned-setups.json)
pub mod spaces;
pub mod thumbs; // (which window pictures stay between openings)

use crate::appicon::{self, Style};
use crate::services::apps::Apps;
use crate::services::capture::{Capturer, Shot};
use crate::services::icons::Icons;
use crate::wayland::State;
use slint::{Rgba8Pixel, SharedPixelBuffer};
use std::any::Any;
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;

pub type Px = SharedPixelBuffer<Rgba8Pixel>;

/// Ask the shell for one of its window-management actions (RustWindows.qml)
pub fn ask(what: &str, args: serde_json::Value) {
    let mut a = vec![serde_json::Value::from(what)];
    if let Some(list) = args.as_array() {
        a.extend(list.iter().cloned());
    }
    crate::shell::ask("wm", serde_json::Value::Array(a));
}

/// A glyph as Icon.qml draws it: Material's Material Symbol when there's one
/// (1.2× the size), else Phosphor's: (text, font family, size factor), for a
/// surface's `WGlyph` (@tessera/wm.slint)
pub fn glyph(name: &str, material: bool, bold: bool) -> (slint::SharedString, slint::SharedString, f32) {
    let g = crate::icons::glyph(name);
    let sym = crate::icons::symbol(g);
    if material && !sym.is_empty() {
        return (sym.into(), "Tessera Symbols".into(), 1.2);
    }
    (g.into(), if bold { "Phosphor-Bold" } else { "Phosphor" }.into(), 1.0)
}

/// Glass's panels: over the plugin's glass nothing (the plugin tints it);
/// without it, the frosted fallback's tint (Theme.glass.frost) over
/// Hyprland's blur (as Search's panels)
pub fn glass_fill(plugin: bool, dark: bool) -> slint::Color {
    let c = |r: f32, g: f32, b: f32, a: f32| slint::Color::from_argb_f32(a, r, g, b);
    match (plugin, dark) {
        (true, _) => c(0.0, 0.0, 0.0, 0.0),
        (false, true) => c(0.11, 0.11, 0.13, 0.62),
        (false, false) => c(0.97, 0.97, 0.98, 0.66),
    }
}

/// A rectangle in a surface (logical px)
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl Rect {
    pub fn has(&self, px: f32, py: f32) -> bool {
        px >= self.x && py >= self.y && px < self.x + self.w && py < self.y + self.h
    }
    pub fn center(&self) -> (f32, f32) {
        (self.x + self.w / 2.0, self.y + self.h / 2.0)
    }
}

pub fn rgb(c: slint::Color) -> [u8; 3] {
    [c.red(), c.green(), c.blue()]
}

pub fn hexc(s: &str) -> slint::Color {
    let v = u32::from_str_radix(s.trim_start_matches('#'), 16).unwrap_or(0);
    slint::Color::from_rgb_u8((v >> 16) as u8, (v >> 8) as u8, v as u8)
}

/// "0x…" for any address
pub fn addr(a: &str) -> String {
    if a.starts_with("0x") {
        a.to_string()
    } else {
        format!("0x{a}")
    }
}

// ── App icons ───────────────────────────────────────────────────────────────

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct IconKey {
    pub path: PathBuf,
    pub px: u32,
    pub style: Style,
}

/// The most app icon pictures kept
const ICON_CACHE: usize = 600;

/// Icons drawn off the UI thread (a part's message)
pub struct IconsDone(pub Vec<(IconKey, Option<Px>)>);

/// App icons by window class or desktop id (Apps.iconFor), each drawn at
/// its size as AppIcon.qml (styled) or IconImage (plain) draws it
#[derive(Default)]
pub struct AppIcons {
    /// the pictures drawn, each with when it was last asked for (`tick`)
    cache: HashMap<IconKey, (slint::Image, u64)>,
    /// counts the asks: the least recently asked go first when there are
    /// too many (clearing them all redrew a big drawer's icons for ever)
    tick: u64,
    pending: HashSet<IconKey>,
    /// files that couldn't be drawn (an SVG resvg refuses, a broken link):
    /// the generic app icon instead, and never queued again (each refresh
    /// queued them anew, drawing them over and over, never showing anything)
    failed: HashSet<PathBuf>,
    /// the icon index those failures were found with
    failed_for: usize,
    queued: Vec<IconKey>,
    styled: Option<Style>,
    plain: Option<Style>,
    /// the pictures drawn that are dark through and through (appicon::dark_logo)
    dark: HashSet<IconKey>,
}

/// The generic app icon (what an app with no icon of its own gets)
fn is_generic(path: &std::path::Path) -> bool {
    path.file_stem().and_then(|s| s.to_str()).is_some_and(|s| matches!(s, "application-x-executable" | "application-default-icon"))
}

impl AppIcons {
    /// The look changed: draw them again (the surface's Theme: its accent,
    /// primaryContainer and onPrimaryContainer)
    pub fn restyle(&mut self, st: &State, accent: slint::Color, container: slint::Color, on_container: slint::Color) {
        let themed = (rgb(container), rgb(on_container));
        let (m, dark) = (st.shell.look.material, st.shell.look.dark);
        let styled = Some(Style::from_settings(&st.shell.cfg, m, dark, rgb(accent), themed));
        let plain = Some(Style::from_settings(&serde_json::json!({"appearance": {"iconStyle": "plain", "iconShape": "none"}}), m, dark, [0, 0, 0], ([0, 0, 0], [0, 0, 0])));
        // (any setting changing calls this: the icons drawn stay unless their style changed)
        if styled == self.styled && plain == self.plain {
            return;
        }
        self.styled = styled;
        self.plain = plain;
        self.cache.clear();
        self.dark.clear();
        self.pending.clear();
    }

    /// Apps.iconFor: the entry's icon (a name or a file), else the class itself
    pub fn path(st: &State, class_or_id: &str) -> Option<PathBuf> {
        let apps = st.shell.get::<Apps>();
        let icons = st.shell.get::<Icons>()?;
        let entry = apps.and_then(|a| a.by_id(class_or_id).or_else(|| a.entry_for(class_or_id)));
        let name = entry.map(|e| e.icon.clone()).filter(|i| !i.is_empty()).unwrap_or_else(|| class_or_id.to_string());
        if own_window(class_or_id) {
            return icons.path(&["preferences-system"], &["application-x-executable"]);
        }
        if name.starts_with('/') {
            return Some(PathBuf::from(name));
        }
        icons.path(&[name.as_str()], &["application-x-executable"])
    }

    /// The picture for this class at `size` logical px, if drawn yet (else
    /// queued: `flush` starts it)
    pub fn get(&mut self, st: &State, class: &str, size: f32, scale: f32, styled: bool) -> Option<slint::Image> {
        self.get_key(st, class, size, scale, styled).1
    }

    /// As `get`, and how it looks: (picture, it's the generic app icon (no
    /// icon of its own), it's dark through and through). The App Drawer
    /// draws a lettered tile for the generic one and a light backing behind
    /// a dark one (#232, #260)
    pub fn get_looks(&mut self, st: &State, class: &str, size: f32, scale: f32, styled: bool) -> (Option<slint::Image>, bool, bool) {
        // (before the icon index is read nothing is known: not generic yet)
        let generic = st.shell.get::<Icons>().is_some() && Self::path(st, class).is_none_or(|p| is_generic(&p) || self.failed.contains(&p));
        let (key, img) = self.get_key(st, class, size, scale, styled);
        let dark = key.is_some_and(|k| self.dark.contains(&k));
        (img, generic, dark)
    }

    fn get_key(&mut self, st: &State, class: &str, size: f32, scale: f32, styled: bool) -> (Option<IconKey>, Option<slint::Image>) {
        match self.lookup(st, class, size, scale, styled) {
            Some((key, img)) => (Some(key), img),
            None => (None, None),
        }
    }

    fn lookup(&mut self, st: &State, class: &str, size: f32, scale: f32, styled: bool) -> Option<(IconKey, Option<slint::Image>)> {
        let style = if styled { self.styled.clone()? } else { self.plain.clone()? };
        // (a new index, the theme rebuilt or changed: failed files are tried again)
        let index = st.shell.get::<Icons>().map_or(0, |i| std::sync::Arc::as_ptr(&i.index) as usize);
        if index != self.failed_for {
            self.failed_for = index;
            self.failed.clear();
        }
        let mut path = Self::path(st, class)?;
        if self.failed.contains(&path) {
            path = st.shell.get::<Icons>()?.path(&[], &["application-x-executable"]).filter(|p| !self.failed.contains(p))?;
        }
        let key = IconKey { path, px: (size * scale.max(1.0)).ceil().max(8.0) as u32, style };
        self.tick += 1;
        let tick = self.tick;
        if let Some(i) = self.cache.get_mut(&key) {
            i.1 = tick;
            let img = i.0.clone();
            return Some((key, Some(img)));
        }
        if !self.pending.contains(&key) && !self.queued.contains(&key) {
            self.queued.push(key.clone());
        }
        Some((key, None))
    }

    /// Draw what's queued (the part hears IconsDone)
    pub fn flush(&mut self, to: impl Fn(Box<dyn Any + Send>) + Send + 'static) {
        if self.queued.is_empty() {
            return;
        }
        let list: Vec<IconKey> = std::mem::take(&mut self.queued);
        self.pending.extend(list.iter().cloned());
        std::thread::spawn(move || {
            let out = list.into_iter().map(|k| {
                let img = appicon::render(&k.path, k.px, &k.style, None);
                (k, img)
            });
            to(Box::new(IconsDone(out.collect())));
        });
    }

    pub fn done(&mut self, d: IconsDone) {
        for (k, px) in d.0 {
            self.pending.remove(&k);
            match px {
                Some(px) => {
                    self.tick += 1;
                    if appicon::dark_logo(px.as_slice().iter().map(|p| [p.r, p.g, p.b, p.a])) {
                        self.dark.insert(k.clone());
                    } else {
                        self.dark.remove(&k);
                    }
                    self.cache.insert(k, (slint::Image::from_rgba8(px), self.tick));
                }
                None => {
                    if crate::perf::on() {
                        eprintln!("debug: icon not drawn: {}", k.path.display());
                    }
                    self.failed.insert(k.path);
                }
            }
        }
        if self.cache.len() > ICON_CACHE {
            // (down to three quarters: the least recently asked for go)
            let mut ticks: Vec<u64> = self.cache.values().map(|v| v.1).collect();
            ticks.sort_unstable();
            let cut = ticks[self.cache.len() - ICON_CACHE * 3 / 4];
            self.cache.retain(|_, v| v.1 >= cut);
            let cache = &self.cache;
            self.dark.retain(|k| cache.contains_key(k));
        }
    }
}

// ── Window pictures ─────────────────────────────────────────────────────────

/// The windows' pictures while a surface shows them (WindowPreview.qml's
/// ScreencopyView): taken when asked, kept until `clear` (after the close
/// animation), live ones taken again about 30 times a second (LiveCapture).
/// With `keep` set they stay between openings instead (24 Dec): `follow` the
/// windows, `reopen` as it opens (each is taken once more, the old one shown
/// until then), `rest` as it closes; `thumbs::plan` says what goes
#[derive(Default)]
pub struct Thumbs {
    cap: Option<Capturer>,
    pub images: HashMap<String, slint::Image>,
    /// small copies of the large ones, for a strip (`small`)
    minis: HashMap<String, slint::Image>,
    pub failed: HashSet<String>,
    asked: HashSet<String>,
    /// the largest each was asked for in this opening
    sizes: HashMap<String, (u32, u32)>,
    live: HashMap<String, (u32, u32)>,
    gen: u64,
    timer: Option<slint::Timer>,
    /// how often live pictures are taken again (ms)
    pub interval: u64,
    /// the most bytes of pictures kept while closed (0: none are kept)
    pub keep: usize,
    /// between `reopen` and `rest`, and which opening it is
    open: bool,
    opening: u64,
    /// kept from an earlier opening, not taken again in this one yet
    stale: HashSet<String>,
    /// the windows there are, as last heard
    wins: Vec<thumbs::Win>,
    /// each picture's process, the opening each window was last shown in, and
    /// the windows a picture was tried of (address -> process)
    pids: HashMap<String, i64>,
    shown: HashMap<String, u64>,
    tried: HashMap<String, i64>,
}

/// A picture wider than a strip's could be, averaged down by whole pixels
/// (None: small enough as it is)
fn shrunk(px: &SharedPixelBuffer<Rgba8Pixel>) -> Option<SharedPixelBuffer<Rgba8Pixel>> {
    let (w, h) = (px.width(), px.height());
    let k = (w.max(h) / 320).min(w).min(h);
    if k < 2 {
        return None;
    }
    let src = px.as_slice();
    let mut out = SharedPixelBuffer::<Rgba8Pixel>::new(w / k, h / k);
    for (i, o) in out.make_mut_slice().iter_mut().enumerate() {
        let (x, y) = (i as u32 % (w / k) * k, i as u32 / (w / k) * k);
        let mut s = [0u32; 4];
        for yy in y..y + k {
            for p in &src[(yy * w + x) as usize..(yy * w + x + k) as usize] {
                s = [s[0] + p.r as u32, s[1] + p.g as u32, s[2] + p.b as u32, s[3] + p.a as u32];
            }
        }
        let n = k * k;
        *o = Rgba8Pixel { r: (s[0] / n) as u8, g: (s[1] / n) as u8, b: (s[2] / n) as u8, a: (s[3] / n) as u8 };
    }
    Some(out)
}

/// Whether `max` asks for clearly more than the `had` it was taken at
fn larger(had: (u32, u32), max: (u32, u32)) -> bool {
    max.0 as f32 > had.0 as f32 * 1.25 || max.1 as f32 > had.1 as f32 * 1.25
}

/// Time for the live pictures (a part's message)
pub struct LiveTick;

impl Thumbs {
    fn capturer(&mut self, st: &State, part: &'static str) -> &Capturer {
        if self.cap.is_none() {
            let to = st.shell.sender(part);
            self.cap = Some(Capturer::spawn(move |s: Shot| to(Box::new(s))));
        }
        self.cap.as_ref().unwrap()
    }

    /// A picture of this window, at most `max` device pixels (once per
    /// clear, unless it's live, or it's needed clearly larger now: All
    /// Windows drew a space's windows from the strip's small pictures, blown
    /// up, once you went to it; 24 Dec)
    pub fn ask(&mut self, st: &State, part: &'static str, address: &str, max: (u32, u32)) {
        if self.open {
            self.shown.insert(address.to_string(), self.opening);
        }
        if self.failed.contains(address) || max.0 == 0 || max.1 == 0 {
            return;
        }
        let small = self.sizes.get(address).is_some_and(|s| larger(*s, max));
        let have = self.images.contains_key(address) && !self.stale.contains(address);
        if (have || self.asked.contains(address)) && !small {
            return;
        }
        self.sizes.insert(address.to_string(), max);
        self.asked.insert(address.to_string());
        let gen = self.gen;
        self.capturer(st, part).ask(address, max, gen);
    }

    /// This window's picture for a small place (a strip): a large one drawn
    /// that small came out as specks
    pub fn small(&self, address: &str) -> Option<&slint::Image> {
        self.minis.get(address).filter(|_| self.images.contains_key(address)).or_else(|| self.images.get(address))
    }

    /// Take these again and again (the rest: once), at `interval` ms
    pub fn set_live(&mut self, st: &State, part: &'static str, live: HashMap<String, (u32, u32)>) {
        self.live = live;
        if self.live.is_empty() {
            self.timer = None;
            return;
        }
        if self.timer.is_none() {
            let t = slint::Timer::default();
            let to = st.shell.sender(part);
            let ms = if self.interval == 0 { 33 } else { self.interval };
            t.start(slint::TimerMode::Repeated, std::time::Duration::from_millis(ms), move || to(Box::new(LiveTick)));
            self.timer = Some(t);
        }
    }

    pub fn tick(&mut self, st: &State, part: &'static str) {
        let want: Vec<(String, (u32, u32))> = self.live.iter().filter(|(a, _)| !self.asked.contains(*a)).map(|(a, m)| (a.clone(), *m)).collect();
        for (a, m) in want {
            self.asked.insert(a.clone());
            self.sizes.insert(a.clone(), m);
            let gen = self.gen;
            self.capturer(st, part).ask(&a, m, gen);
        }
    }

    /// A picture came; true when it's one to show
    pub fn got(&mut self, s: Shot) -> bool {
        if s.tag != self.gen {
            return false;
        }
        self.asked.remove(&s.address);
        // (also when it failed: the old one stays, and isn't asked again on
        // every rebuild)
        self.stale.remove(&s.address);
        if self.keep > 0 {
            // (closed meanwhile: its address may be another window's next)
            let Some(pid) = self.wins.iter().find(|w| w.address == s.address).map(|w| w.pid) else { return false };
            self.tried.insert(s.address.clone(), pid);
            if s.px.is_some() {
                self.pids.insert(s.address.clone(), pid);
            }
        }
        match s.px {
            Some(px) => {
                self.failed.remove(&s.address);
                match shrunk(&px) {
                    Some(m) => self.minis.insert(s.address.clone(), slint::Image::from_rgba8(m)),
                    None => self.minis.remove(&s.address),
                };
                self.images.insert(s.address, slint::Image::from_rgba8(px));
            }
            None => {
                if !self.images.contains_key(&s.address) {
                    self.failed.insert(s.address);
                }
            }
        }
        if self.keep > 0 && !self.open {
            self.apply(thumbs::When::Closed);
        }
        true
    }

    /// The windows changed: pictures of those gone are dropped (`keep`)
    pub fn follow(&mut self, clients: &[crate::services::clients::Client]) {
        self.wins = clients.iter().map(thumbs::Win::of).collect();
        let wins: HashMap<&str, i64> = self.wins.iter().map(|w| (w.address.as_str(), w.pid)).collect();
        self.tried.retain(|a, pid| wins.get(a.as_str()) == Some(pid));
        self.shown.retain(|a, _| wins.contains_key(a.as_str()));
        self.failed.retain(|a| wins.contains_key(a.as_str()));
        self.apply(if self.open { thumbs::When::Open } else { thumbs::When::Closed });
    }

    /// It opens: the pictures kept show at once, and `ask` takes each again
    /// once, in its place
    pub fn reopen(&mut self) {
        self.gen += 1;
        self.opening += 1;
        self.open = true;
        self.failed.clear();
        self.asked.clear();
        self.sizes.clear();
        self.stale = self.apply(thumbs::When::Opening).into_iter().collect();
    }

    /// It closed: the live ones stop, the pictures stay, up to `keep` bytes
    /// (those still on their way are kept too)
    pub fn rest(&mut self) {
        self.open = false;
        self.live.clear();
        self.timer = None;
        self.apply(thumbs::When::Closed);
    }

    /// Windows to take a first picture of while closed (each only once)
    pub fn missing(&self) -> Vec<thumbs::Win> {
        let take = self.plan(thumbs::When::Closed).take;
        self.wins.iter().filter(|w| take.contains(&w.address) && !self.asked.contains(&w.address)).cloned().collect()
    }

    fn plan(&self, when: thumbs::When) -> thumbs::Plan {
        let kept: Vec<thumbs::Kept> = self
            .images
            .iter()
            .map(|(a, i)| thumbs::Kept { address: a, pid: self.pids.get(a).copied().unwrap_or(0), size: (i.size().width, i.size().height), shown: self.shown.get(a).copied().unwrap_or(0) })
            .collect();
        thumbs::plan(&kept, &self.wins, &self.tried, when, self.keep)
    }

    /// Drop what the plan drops; what it takes
    fn apply(&mut self, when: thumbs::When) -> Vec<String> {
        let p = self.plan(when);
        for a in &p.drop {
            self.images.remove(a);
            self.minis.remove(a);
            self.pids.remove(a);
            self.stale.remove(a);
        }
        p.take
    }

    /// Forget every picture (the surface closed), and stop the live ones
    pub fn clear(&mut self) {
        self.gen += 1;
        self.images.clear();
        self.minis.clear();
        self.failed.clear();
        self.asked.clear();
        self.sizes.clear();
        self.live.clear();
        self.timer = None;
    }

    /// Take them again (reopened before the last close finished)
    pub fn retake(&mut self) {
        self.gen += 1;
        self.failed.clear();
        self.asked.clear();
        self.sizes.clear();
        self.images.clear();
        self.minis.clear();
    }
}

// ── The wallpaper ───────────────────────────────────────────────────────────

/// The wallpaper as a small picture (Image's sourceSize), for the spaces'
/// miniatures (overview.wallpapers)
pub struct WallPicture(pub String, pub Option<Px>);

#[derive(Default)]
pub struct Wall {
    pub path: String,
    pub image: Option<slint::Image>,
    asked: String,
    /// the displays with a picture of their own: connector -> its path, and
    /// those pictures (None: on its way; 24 Dec)
    own: std::collections::HashMap<String, String>,
    own_images: std::collections::HashMap<String, Option<slint::Image>>,
}

impl Wall {
    pub fn want(&mut self, st: &State, part: &'static str, size: (u32, u32)) {
        self.own = st.outputs_now().into_iter().filter_map(|(_, n)| crate::wallpaper::own(st, &n).map(|p| (n, p))).collect();
        let own = &self.own;
        self.own_images.retain(|p, _| own.values().any(|o| o == p));
        for p in own.values() {
            if !self.own_images.contains_key(p) {
                self.own_images.insert(p.clone(), None);
                Self::load(st, part, p.clone(), size);
            }
        }
        let p = crate::wallpaper::showing_now(&st.shell.cfg, st.shell.look.material);
        if p == self.asked {
            return;
        }
        self.asked = p.clone();
        if p.is_empty() {
            self.path.clear();
            self.image = None;
            return;
        }
        Self::load(st, part, p, size);
    }

    /// The picture for this screen: its own, else the one for every display
    /// (also while its own is on its way)
    pub fn on(&self, output: &str) -> Option<slint::Image> {
        self.own.get(output).and_then(|p| self.own_images.get(p)).cloned().flatten().or_else(|| self.image.clone())
    }

    fn load(st: &State, part: &'static str, p: String, size: (u32, u32)) {
        let to = st.shell.sender(part);
        std::thread::spawn(move || {
            let px = image::open(&p).ok().map(|i| {
                let t = i.resize_to_fill(size.0, size.1, image::imageops::FilterType::Triangle).to_rgba8();
                let mut b = Px::new(t.width(), t.height());
                b.make_mut_bytes().copy_from_slice(t.as_raw());
                b
            });
            to(Box::new(WallPicture(p, px)));
        });
    }

    pub fn got(&mut self, w: WallPicture) {
        let image = w.1.map(slint::Image::from_rgba8);
        if let Some(i) = self.own_images.get_mut(&w.0) {
            i.clone_from(&image);
        }
        if w.0 == self.asked {
            self.path = w.0;
            self.image = image;
        }
    }
}

/// overview.* settings, with Config.qml's defaults
#[derive(Clone, Debug, PartialEq)]
pub struct OverviewCfg {
    /// snapshot | live | hybrid
    pub previews: String,
    /// grid | macos
    pub style: String,
    pub wallpapers: bool,
    /// rows | each
    pub displays: String,
}

impl OverviewCfg {
    pub fn read(cfg: &serde_json::Value) -> Self {
        let o = &cfg["overview"];
        let s = |k: &str, d: &str| o[k].as_str().unwrap_or(d).to_string();
        let previews = s("previews", "snapshot");
        Self {
            previews: if previews == "live" || previews == "hybrid" { previews } else { "snapshot".into() },
            style: s("style", "grid"),
            wallpapers: o["wallpapers"].as_bool().unwrap_or(false),
            displays: s("displays", "rows"),
        }
    }
}

/// A space dragged from place `from` to place `to` among `n`: each one's new
/// place. It goes in there, before or after any other; the ones between make
/// room by one (none is swapped).
pub fn make_way(n: usize, from: usize, to: usize) -> Vec<usize> {
    (0..n)
        .map(|i| match i {
            _ if i == from => to,
            _ if from < i && i <= to => i - 1,
            _ if to <= i && i < from => i + 1,
            _ => i,
        })
        .collect()
}

/// A dropped space on its way: the windows and the space each will be on
/// (the spaces keep their numbers, their windows move), and since when
#[derive(Clone, Debug)]
pub struct Landing {
    pub to: Vec<(String, i32)>,
    pub since: std::time::Instant,
}

impl Landing {
    /// How long the spaces stand as dropped, waiting for the windows
    pub const WAIT: std::time::Duration = std::time::Duration::from_millis(900);

    /// Space `id` dropped at `drop`'s place in `order`
    pub fn new(order: &[i32], id: i32, drop: i32, clients: &[crate::services::clients::Client]) -> Option<Self> {
        let at = |x: i32| order.iter().position(|i| *i == x);
        let way = make_way(order.len(), at(id)?, at(drop)?);
        let to = clients.iter().filter_map(|c| at(c.workspace.id).map(|i| (c.address.clone(), order[way[i]]))).collect();
        Some(Landing { to, since: std::time::Instant::now() })
    }

    /// Every window is there (or gone), or it took too long
    pub fn done(&self, clients: &[crate::services::clients::Client]) -> bool {
        self.since.elapsed() >= Self::WAIT || self.to.iter().all(|(a, ws)| clients.iter().find(|c| c.address == *a).is_none_or(|c| c.workspace.id == *ws))
    }
}

#[cfg(test)]
mod way_tests {
    #[test]
    fn a_large_picture_gets_a_small_copy_of_its_average() {
        use super::{shrunk, Rgba8Pixel, SharedPixelBuffer};
        let mut b = SharedPixelBuffer::<Rgba8Pixel>::new(1300, 700);
        for (i, p) in b.make_mut_slice().iter_mut().enumerate() {
            let v = if (i % 1300 + i / 1300) % 2 == 0 { 255 } else { 0 };
            *p = Rgba8Pixel { r: v, g: v, b: v, a: 255 };
        }
        let s = shrunk(&b).unwrap();
        assert_eq!((s.width(), s.height()), (325, 175));
        assert!(s.as_slice().iter().all(|p| p.r.abs_diff(127) < 2 && p.a == 255));
        assert!(shrunk(&SharedPixelBuffer::<Rgba8Pixel>::new(300, 200)).is_none());
    }

    #[test]
    fn a_strips_picture_is_taken_again_for_the_stage() {
        use super::larger;
        assert!(larger((150, 84), (1500, 816)));
        assert!(!larger((1500, 816), (150, 84)));
        assert!(!larger((150, 84), (160, 90)));
    }

    #[test]
    fn a_dragged_space_goes_in_and_the_others_make_room() {
        use super::make_way;
        assert_eq!(make_way(5, 0, 3), [3, 0, 1, 2, 4]); // 1 after 4
        assert_eq!(make_way(5, 3, 0), [1, 2, 3, 0, 4]); // 4 before 1
        assert_eq!(make_way(4, 2, 2), [0, 1, 2, 3]); // put back
        assert_eq!(make_way(4, 1, 3), [0, 3, 1, 2]); // to the end
    }
}

/// menubar.spacesShown (Config.qml: open): the bar, Overview and All Windows
/// list only the spaces there are; "fixed": always workspaceCount
pub fn spaces_open(cfg: &serde_json::Value) -> bool {
    cfg["menubar"]["spacesShown"].as_str() != Some("fixed")
}

/// workspaces.numbering (Config.qml: perDisplay): "sequential" numbers the
/// spaces 1..n across all displays, left to right; each display its own
/// otherwise. Only with spaces_open (fixed numbers stay per display).
pub fn spaces_sequential(cfg: &serde_json::Value) -> bool {
    cfg["workspaces"]["numbering"].as_str() == Some("sequential")
}

/// menubar.workspaceCount (Config.qml: 5)
pub fn workspace_count(cfg: &serde_json::Value) -> i32 {
    // (1..30, as the menu bar reads it: a hand-edited 150 ran into the next
    // display's block of space ids, 100 apart; 5.0 counts as 5)
    let v = &cfg["menubar"]["workspaceCount"];
    let n = v.as_i64().or_else(|| v.as_f64().filter(|f| f.is_finite()).map(|f| f.round() as i64)).unwrap_or(5);
    n.clamp(1, 30) as i32
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn the_generic_icon_is_known() {
        assert!(is_generic(std::path::Path::new("/usr/share/icons/hicolor/48x48/apps/application-x-executable.png")));
        assert!(is_generic(std::path::Path::new("/usr/share/icons/Adwaita/scalable/apps/application-default-icon.svg")));
        assert!(!is_generic(std::path::Path::new("/usr/share/icons/hicolor/scalable/apps/firefox.svg")));
    }

    #[test]
    fn settings_with_the_shells_defaults() {
        let c = OverviewCfg::read(&json!({}));
        assert_eq!((c.previews.as_str(), c.style.as_str(), c.wallpapers, c.displays.as_str()), ("snapshot", "grid", false, "rows"));
        let c = OverviewCfg::read(&json!({"overview": {"previews": "nonsense", "style": "macos", "wallpapers": true}}));
        assert_eq!((c.previews.as_str(), c.style.as_str(), c.wallpapers), ("snapshot", "macos", true));
        assert_eq!(workspace_count(&json!({"menubar": {"workspaceCount": 8}})), 8);
        assert_eq!(addr("5f1"), "0x5f1");
        assert_eq!(addr("0x5f1"), "0x5f1");
    }

}

/// The shell's own windows (Settings, Software): the QML shell's were all
/// "org.quickshell"; tessera-ui names its own (Apps.qml iconFor/activeName)
pub fn own_window(id: &str) -> bool {
    matches!(id, "org.quickshell" | "tessera-settings" | "tessera-appstore")
}
