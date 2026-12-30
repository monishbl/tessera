//! A Settings page as Rust builds it: blocks (Group.qml, a PagePart's
//! heading, MoreOptions, a paragraph, a page group's own view) of rows
//! (Row.qml, SubpageLink.qml) with their controls, and what each control
//! does (a closure, run when Slint says `act(id, …)`). A page is built again
//! after every change, from the settings and the system's data, as the QML
//! pages' bindings re-evaluate.
//!
//! A page (pages/*.rs):
//!
//! ```ignore
//! pub fn dock(cx: &mut Ctx, p: &mut Page) {
//!     let on = cx.b("dock.enabled");
//!     let g = p.group("");
//!     g.row(Row::new("Show the dock").switch(on, cx.toggle("dock.enabled")));
//!     let g = p.group("").dim(!on);
//!     g.row(Row::new("Size").detail(format!("{} px", cx.i("dock.iconSize")))
//!         .slider(cx.f("dock.iconSize"), 32.0, 72.0, 2.0, cx.num("dock.iconSize", 1.0)).width(220.0));
//!     if p.more(cx) { /* the folded-away groups */ }
//!     p.part(cx, "Quick Settings", super::look::controlcenter);
//! }
//! ```

use super::config::{self, Cfg};
use crate::shell::Shell;
use crate::ui;
use serde_json::Value;
use slint::{Color, Image, Model, ModelRc, SharedString, VecModel};
use std::collections::HashMap;
use std::rc::Rc;

// ── What a control says ─────────────────────────────────────────────────

/// What Slint's `act(id, i, f, s)` carried: a segment's or button's index,
/// a slider's value, a field's text (`i`: 0 while typing, 1 committed)
#[derive(Clone, Debug, Default)]
pub struct Arg {
    pub i: i32,
    pub f: f32,
    pub s: String,
    /// the row's id (a path row's file chooser answers to it)
    pub id: String,
}

pub type Action = Rc<dyn Fn(&mut Ctx, &Arg)>;

/// A thing a page asked for that only the window can do
#[derive(Default)]
pub struct Out {
    pub actions: Vec<Action>,
    /// services to start (st.shell.want)
    pub want: Vec<&'static str>,
    /// a toast: its text, and its Undo
    pub toast: Option<(String, Option<Action>)>,
    /// go to a page (and show a row on it)
    pub go: Option<(String, String)>,
    /// build the page again (after an action, it is anyway)
    pub rebuild: bool,
    /// close the window
    pub close: bool,
    /// menus for buttons that open one: id -> items
    pub menus: HashMap<String, Vec<MenuItem>>,
    /// a file chooser for a path row: (row id, folder, title, start, filter)
    pub pick: Option<(String, bool, String, String, String)>,
    /// pictures to decode: (key, path, width, height)
    pub pictures: Vec<(String, String, u32, u32)>,
    /// app icons to draw (AppIcon.qml's styles): (key, path, px, style)
    pub icons: Vec<(String, std::path::PathBuf, u32, crate::appicon::Style)>,
}

#[derive(Clone, Debug, Default)]
pub struct MenuItem {
    pub text: String,
    pub checked: bool,
    pub danger: bool,
    pub enabled: bool,
    pub icon: String,
    /// a line above it (the QML menus' separators)
    pub separator: bool,
}

impl MenuItem {
    pub fn new(text: impl Into<String>) -> Self {
        Self { text: text.into(), enabled: true, ..Default::default() }
    }
    pub fn checked(mut self, on: bool) -> Self {
        self.checked = on;
        self
    }
    pub fn danger(mut self) -> Self {
        self.danger = true;
        self
    }
    pub fn enabled(mut self, on: bool) -> Self {
        self.enabled = on;
        self
    }
    pub fn icon(mut self, name: &str) -> Self {
        self.icon = name.into();
        self
    }
    /// A separator above it
    pub fn after_line(mut self) -> Self {
        self.separator = true;
        self
    }
}

/// Page-local state (a search field's text, More options open, a list read
/// from a command): kept while Settings is open, by key
pub type Local = HashMap<String, Value>;

thread_local! {
    /// Every page being built for the search list (index.rs, #887): what a
    /// page asks for while it's built does nothing then (no helper run, no
    /// request to the shell, no thread), only its rows are read
    static INDEXING: std::cell::Cell<bool> = std::cell::Cell::new(false);
}

/// The pages being built for the search list (on this thread)
pub fn indexing() -> bool {
    INDEXING.with(|i| i.get())
}

/// Runs `f` with the pages built for the search list only
pub fn while_indexing<T>(f: impl FnOnce() -> T) -> T {
    INDEXING.with(|i| i.set(true));
    let out = f();
    INDEXING.with(|i| i.set(false));
    out
}

/// What a page builder and an action see
pub struct Ctx<'a> {
    /// the look, the services' data (`shell.get::<T>()`), the plugin
    pub shell: &'a Shell,
    pub cfg: &'a mut Cfg,
    /// what the QML shell says (its RustBridge: accounts, updates, Focus…),
    /// by page group: `cx.feed["look"]["daylight"]`
    pub feed: &'a Value,
    pub local: &'a mut Local,
    /// the page on show ("about/health")
    pub page: &'a str,
    pub material: bool,
    pub dark: bool,
    pub out: &'a mut Out,
    pub tx: smithay_client_toolkit::reexports::calloop::channel::Sender<crate::Msg>,
    /// the screens there are now, by name (Quickshell.screens)
    pub screens: Vec<String>,
    /// pictures decoded so far (`picture`)
    pub pictures: &'a HashMap<String, Option<Image>>,
}

impl<'a> Ctx<'a> {
    // Settings (config.json with Config.qml's defaults)
    pub fn get(&self, path: &str) -> Value {
        self.cfg.get(path)
    }
    pub fn b(&self, path: &str) -> bool {
        self.cfg.b(path)
    }
    pub fn s(&self, path: &str) -> String {
        self.cfg.s(path)
    }
    pub fn f(&self, path: &str) -> f32 {
        self.cfg.f(path) as f32
    }
    pub fn i(&self, path: &str) -> i64 {
        self.cfg.i(path)
    }
    pub fn list(&self, path: &str) -> Vec<String> {
        self.cfg.list(path)
    }
    /// 24-hour clocks: appearance.clockHours, else the system language's (tessera_core::locale)
    pub fn clock24(&self) -> bool {
        tessera_core::locale::clock24(&serde_json::json!({"appearance": {"clockHours": self.get("appearance.clockHours"), "clock24": self.get("appearance.clock24")}}))
    }
    /// Change a setting (written to config.json a moment later)
    pub fn set(&mut self, path: &str, value: impl Into<Value>) {
        self.cfg.set(path, value.into());
    }
    /// A number, an integer where Config.qml's property is an int
    pub fn set_num(&mut self, path: &str, n: f64) {
        self.cfg.set(path, config::number_for(path, n));
    }

    /// What a control does: an id for its row (its place, and the page it's
    /// on: a field left as another page opens can say its text after that one
    /// is shown, lib.rs `action_of`)
    pub fn on(&mut self, f: impl Fn(&mut Ctx, &Arg) + 'static) -> String {
        self.out.actions.push(Rc::new(f));
        format!("a{}@{}", self.out.actions.len() - 1, self.page)
    }
    /// A switch for a boolean setting
    pub fn toggle(&mut self, path: &str) -> String {
        let path = path.to_string();
        self.on(move |cx, _| {
            let v = cx.b(&path);
            cx.set(&path, !v);
        })
    }
    /// A segmented control or choice for a setting: the n-th value
    pub fn pick(&mut self, path: &str, values: &[&str]) -> String {
        let path = path.to_string();
        let values: Vec<String> = values.iter().map(|s| s.to_string()).collect();
        self.on(move |cx, a| {
            if let Some(v) = values.get(a.i.max(0) as usize) {
                cx.set(&path, v.clone());
            }
        })
    }
    /// The same with any JSON values
    pub fn pick_values(&mut self, path: &str, values: Vec<Value>) -> String {
        let path = path.to_string();
        self.on(move |cx, a| {
            if let Some(v) = values.get(a.i.max(0) as usize) {
                cx.set(&path, v.clone());
            }
        })
    }
    /// A slider for a number setting, rounded to `round` (0: as it is)
    pub fn num(&mut self, path: &str, round: f64) -> String {
        let path = path.to_string();
        self.on(move |cx, a| {
            let v = if round > 0.0 { (a.f as f64 / round).round() * round } else { a.f as f64 };
            cx.set_num(&path, v);
        })
    }
    /// A text field for a string setting (committed: Enter or leaving it)
    pub fn text(&mut self, path: &str) -> String {
        let path = path.to_string();
        self.on(move |cx, a| {
            if a.i == 1 && cx.s(&path) != a.s {
                cx.set(&path, a.s.clone());
            }
        })
    }
    /// A path row for a string setting (PathField.qml): the typed path
    /// (~ for home), or Choose… opens a file chooser (`folder`, `filter`
    /// e.g. "Images|*.jpg *.png")
    pub fn path_setting(&mut self, path: &str, folder: bool, filter: &str) -> String {
        let (path, filter) = (path.to_string(), filter.to_string());
        self.on(move |cx, a| {
            if a.i == 2 {
                let cur = cx.s(&path);
                let start = if cur.is_empty() { "~".to_string() } else if folder { cur } else { cur.rsplit_once('/').map_or(cur.clone(), |x| x.0.to_string()) };
                let title = if folder { "Choose a folder" } else { "Choose a file" };
                cx.choose_file(&a.id, folder, title, &start, &filter);
            } else if a.i == 1 {
                let p = expand_home(a.s.trim(), &std::env::var("HOME").unwrap_or_default());
                if p != cx.s(&path) {
                    cx.set(&path, p);
                }
            }
        })
    }
    /// A link's action: go to a page, and show a row on it
    pub fn link(&mut self, page: &str, target: &str) -> String {
        let (page, target) = (page.to_string(), target.to_string());
        self.on(move |cx, _| cx.go(&page, &target))
    }
    pub fn go(&mut self, page: &str, target: &str) {
        self.out.go = Some((page.to_string(), target.to_string()));
    }
    /// A button that loses something asks first: the first press says what
    /// it will do ("Press Forget again to …"), a second within six seconds
    /// does it. True on that second press (audit #114)
    pub fn confirmed(&mut self, key: &str, ask: impl Into<String>) -> bool {
        let k = format!("confirm.{key}");
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as f64).unwrap_or(0.0);
        let at = self.local.get(&k).and_then(Value::as_f64).unwrap_or(0.0);
        if at > 0.0 && now - at < 6000.0 {
            self.local.remove(&k);
            return true;
        }
        self.local.insert(k, Value::from(now));
        self.toast(ask, None);
        false
    }
    pub fn toast(&mut self, text: impl Into<String>, undo: Option<Action>) {
        self.out.toast = Some((text.into(), undo));
    }
    pub fn want(&mut self, service: &'static str) {
        if !self.out.want.contains(&service) {
            self.out.want.push(service);
        }
    }
    pub fn close(&mut self) {
        self.out.close = true;
    }
    /// A button that opens a menu: its items (picking one acts with its index)
    pub fn menu(&mut self, id: &str, items: Vec<MenuItem>) {
        self.out.menus.insert(id.to_string(), items);
    }

    // Page-local state
    pub fn local_b(&self, key: &str) -> bool {
        self.local.get(key).and_then(Value::as_bool).unwrap_or(false)
    }
    pub fn local_s(&self, key: &str) -> String {
        self.local.get(key).and_then(Value::as_str).unwrap_or("").to_string()
    }
    pub fn local_set(&mut self, key: &str, v: impl Into<Value>) {
        self.local.insert(key.to_string(), v.into());
    }

    /// Something only the QML shell does (its RustBridge.qml's
    /// `settings.act`, by page group): `cx.ask("look", "repairShell", json!([]))`
    pub fn ask(&self, group: &str, what: &str, args: Value) {
        if indexing() {
            return;
        }
        let mut a = vec![Value::from("act"), Value::from(group), Value::from(what)];
        if let Value::Array(x) = args {
            a.extend(x);
        } else if !args.is_null() {
            a.push(args);
        }
        crate::shell::ask("settings", Value::Array(a));
    }

    /// Work off the UI thread (a command's output, a file): its result lands
    /// in `local[key]` and the page is built again. Once per key while it
    /// runs (`local[key + ".busy"]`)
    pub fn spawn(&mut self, key: &str, f: impl FnOnce() -> Value + Send + 'static) {
        if indexing() {
            return;
        }
        let busy = format!("{key}.busy");
        if self.local_b(&busy) {
            return;
        }
        self.local_set(&busy, true);
        let tx = self.tx.clone();
        let key = key.to_string();
        std::thread::spawn(move || {
            let v = f();
            let _ = tx.send(crate::Msg::Part(super::NAME, Box::new(super::M::Local(key, v))));
        });
    }
    /// `spawn`, telling how it goes: each value `f` passes to its `say` lands
    /// in `local[progress]` (the page is built again), its result in `local[key]`
    pub fn spawn_progress(&mut self, key: &str, progress: &str, f: impl FnOnce(&dyn Fn(Value)) -> Value + Send + 'static) {
        if indexing() {
            return;
        }
        let busy = format!("{key}.busy");
        if self.local_b(&busy) {
            return;
        }
        self.local_set(&busy, true);
        let tx = self.tx.clone();
        let (key, progress) = (key.to_string(), progress.to_string());
        std::thread::spawn(move || {
            let t = tx.clone();
            let say = move |v: Value| {
                let _ = t.send(crate::Msg::Part(super::NAME, Box::new(super::M::Local(progress.clone(), v))));
            };
            let v = f(&say);
            let _ = tx.send(crate::Msg::Part(super::NAME, Box::new(super::M::Local(key, v))));
        });
    }
    /// Read once while Settings is open: `local[key]`, spawning `f` the first
    /// time. What the last opening read shows until `f` has answered
    pub fn once(&mut self, key: &str, f: impl FnOnce() -> Value + Send + 'static) -> Value {
        let old = self.local.get(key).cloned();
        if indexing() {
            return old.unwrap_or_default();
        }
        if !unread(self.local, key) {
            return old.unwrap_or_default();
        }
        // (noted, so opening Settings again reads it afresh: it was kept for
        // the whole shell session, a new wallpaper or icon theme never
        // showed; audit #111)
        if let Some(o) = self.local.entry(ONCE_KEYS.to_string()).or_insert_with(|| serde_json::json!({})).as_object_mut() {
            o.insert(key.to_string(), Value::Bool(true));
        }
        self.spawn(key, f);
        old.unwrap_or_default()
    }

    /// A picture from a file, decoded off the UI thread to cover a `w`×`h`
    /// box (pixels): None until it's ready (the page is built again then),
    /// and None for good when it can't be read
    pub fn picture(&mut self, path: &str, w: u32, h: u32) -> Option<Image> {
        self.picture_as(path, w, h, "")
    }
    /// The same for a file that changes in place: a new `version` reads it
    /// again
    pub fn picture_as(&mut self, path: &str, w: u32, h: u32, version: &str) -> Option<Image> {
        let key = if version.is_empty() { format!("{path}@{w}x{h}") } else { format!("{path}@{w}x{h}#{version}") };
        match self.pictures.get(&key) {
            Some(i) => i.clone(),
            None => {
                self.out.pictures.push((key, path.to_string(), w, h));
                None
            }
        }
    }
    /// An app icon file drawn `px` pixels in `style`, off the UI thread (a
    /// page of apps drew every icon before it showed): None until it's ready
    /// (the page is built again then), and None for good when it can't be read
    pub fn icon(&mut self, path: &std::path::Path, px: u32, style: crate::appicon::Style) -> Option<Image> {
        let last = format!("icon:{}@{px}:{}", path.display(), style.tiled);
        let key = format!("{last}{STYLED}{style:?}");
        match self.pictures.get(&key) {
            Some(i) => i.clone(),
            None => {
                self.out.icons.push((key, path.to_path_buf(), px, style));
                // (dark or another icon style just chosen: as it was until
                // it's drawn again, not a page of empty places)
                self.pictures.get(&last).cloned().flatten()
            }
        }
    }
    /// An icon as it is (no tile, no style), off the UI thread: `icon`
    pub fn plain_icon(&mut self, path: &std::path::Path, px: u32) -> Option<Image> {
        let style = crate::appicon::Style { mode: 0, tiled: false, dark: self.dark, contrast: 0, tint: [0; 3], tile: None, tile_from: "auto".into(), accent: [0; 3] };
        self.icon(path, px, style)
    }
    /// Choose a file for a path row (PathField's Choose…): the row's action
    /// gets the path (`i` 1) when one is chosen
    pub fn choose_file(&mut self, id: &str, folder: bool, title: &str, start: &str, filter: &str) {
        self.out.pick = Some((id.to_string(), folder, title.to_string(), start.to_string(), filter.to_string()));
    }

    /// A program's output (stdout, trimmed); "" when it failed
    pub fn run(cmd: &[&str]) -> String {
        if indexing() {
            return String::new();
        }
        std::process::Command::new(cmd[0])
            .args(&cmd[1..])
            .stdin(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .output()
            .ok()
            .filter(|o| o.status.success())
            .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
            .unwrap_or_default()
    }
    /// Run something and forget it (off the UI thread)
    pub fn detach(cmd: Vec<String>) {
        if indexing() {
            return;
        }
        std::thread::spawn(move || {
            let _ = std::process::Command::new(&cmd[0]).args(&cmd[1..]).stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null()).status();
        });
    }
}

// ── Icons ───────────────────────────────────────────────────────────────

/// An icon by Phosphor name: its glyph and Material's symbol
pub fn ic(name: &str) -> ui::SIc {
    if name.is_empty() {
        return ui::SIc::default();
    }
    let p = crate::icons::glyph(name);
    ui::SIc { p: p.into(), m: crate::icons::symbol(p).into() }
}

/// "#RRGGBB" (or "#AARRGGBB") as a colour
pub fn color(hex: &str) -> Color {
    let h = hex.trim_start_matches('#');
    let n = u32::from_str_radix(h, 16).unwrap_or(0x808080);
    match h.len() {
        8 => Color::from_argb_u8((n >> 24) as u8, (n >> 16) as u8, (n >> 8) as u8, n as u8),
        _ => Color::from_rgb_u8((n >> 16) as u8, (n >> 8) as u8, n as u8),
    }
}

// ── Items ───────────────────────────────────────────────────────────────

/// A small item: a segment, a chip, a button, a swatch, a custom view's datum
#[derive(Clone, Debug, Default)]
pub struct Opt {
    pub text: String,
    pub detail: String,
    pub icon: String,
    pub on: bool,
    pub off: bool,
    pub style: i32,
    pub color: Option<Color>,
    pub image: Option<Image>,
    pub num: f32,
    pub id: String,
    /// Text with its marks (update notes: bold, lists, links)
    pub md: Option<slint::StyledText>,
}

impl Opt {
    pub fn new(text: impl Into<String>) -> Self {
        Self { text: text.into(), ..Default::default() }
    }
    pub fn detail(mut self, d: impl Into<String>) -> Self {
        self.detail = d.into();
        self
    }
    pub fn icon(mut self, name: &str) -> Self {
        self.icon = name.into();
        self
    }
    pub fn on(mut self, on: bool) -> Self {
        self.on = on;
        self
    }
    pub fn off(mut self, off: bool) -> Self {
        self.off = off;
        self
    }
    pub fn style(mut self, s: i32) -> Self {
        self.style = s;
        self
    }
    pub fn primary(self) -> Self {
        self.style(1)
    }
    pub fn danger(self) -> Self {
        self.style(2)
    }
    pub fn minor(self) -> Self {
        self.style(3)
    }
    pub fn color(mut self, c: Color) -> Self {
        self.color = Some(c);
        self
    }
    pub fn image(mut self, i: Image) -> Self {
        self.image = Some(i);
        self
    }
    pub fn num(mut self, n: f32) -> Self {
        self.num = n;
        self
    }
    pub fn id(mut self, id: impl Into<String>) -> Self {
        self.id = id.into();
        self
    }
    pub fn styled(mut self, t: slint::StyledText) -> Self {
        self.md = Some(t);
        self
    }
    fn to_ui(&self) -> ui::SOpt {
        ui::SOpt {
            text: self.text.as_str().into(),
            detail: self.detail.as_str().into(),
            icon: ic(&self.icon),
            on: self.on,
            off: self.off,
            style: self.style,
            color: self.color.unwrap_or_default(),
            image: self.image.clone().unwrap_or_default(),
            num: self.num,
            id: self.id.as_str().into(),
            md: self.md.clone().unwrap_or_default(),
        }
    }
}

/// A button among a row's buttons
pub fn btn(text: impl Into<String>) -> Opt {
    Opt::new(text)
}

/// A row's own list: `keep` changes it in place, so it is never one two rows
/// share (`rows::shared`'s: one row's button greyed greyed every row's)
fn opts(v: &[Opt]) -> ModelRc<ui::SOpt> {
    if v.is_empty() {
        return ModelRc::default();
    }
    ModelRc::new(VecModel::from(v.iter().map(Opt::to_ui).collect::<Vec<_>>()))
}

// ── Rows ────────────────────────────────────────────────────────────────

#[derive(Clone, Debug, Default, PartialEq)]
pub enum Kind {
    #[default]
    Row,
    Link,
    Text,
    Custom,
}

/// One row: a label (and detail) with a control on the right, a link to a
/// page, a line of text, or a page group's own view
#[derive(Clone, Default)]
pub struct Row {
    pub id: String,
    pub kind: Kind,
    pub label: String,
    pub detail: String,
    pub icon: String,
    pub tone: i32,
    pub value: String,
    pub control: &'static str,
    pub on: bool,
    pub enabled: bool,
    pub num: f32,
    pub from: f32,
    pub to: f32,
    pub step: f32,
    pub low: String,
    pub high: String,
    pub index: i32,
    pub opts: Vec<Opt>,
    pub text: String,
    pub placeholder: String,
    pub secret: bool,
    pub width: f32,
    pub style: i32,
    pub busy: bool,
    pub visible: bool,
    pub flash: bool,
    /// the whole row at half (QML: `opacity: enabled ? 1 : 0.5` on the row)
    pub faded: bool,
    pub group: String,
    pub sub: String,
    pub data: Vec<Opt>,
    pub image: Option<Image>,
    /// a link: where it goes
    pub page: String,
    pub target: String,
}

impl Row {
    pub fn new(label: impl Into<String>) -> Self {
        Self { label: label.into(), enabled: true, visible: true, index: -1, ..Default::default() }
    }
    /// A row that opens a page (SubpageLink.qml): `target` a row there to show
    pub fn link(label: impl Into<String>, page: &str) -> Self {
        Self { kind: Kind::Link, page: page.into(), ..Self::new(label) }
    }
    /// A line of text in a group (a status, an explanation)
    pub fn text(text: impl Into<String>) -> Self {
        Self { kind: Kind::Text, tone: 1, ..Self::new(text) }
    }
    /// A page group's own view as a row (settings-<group>.slint's <Group>Ctl
    /// with `r.sub`): `id` its action
    pub fn custom(group: &str, sub: &str) -> Self {
        Self { kind: Kind::Custom, group: group.into(), sub: sub.into(), ..Self::new("") }
    }

    pub fn detail(mut self, d: impl Into<String>) -> Self {
        self.detail = d.into();
        self
    }
    pub fn icon(mut self, name: &str) -> Self {
        self.icon = name.into();
        self
    }
    /// The label's colour: 0 label, 1 secondary, 2 danger, 3 success
    pub fn tone(mut self, t: i32) -> Self {
        self.tone = t;
        self
    }
    pub fn value(mut self, v: impl Into<String>) -> Self {
        self.value = v.into();
        self
    }
    pub fn target(mut self, t: &str) -> Self {
        self.target = t.into();
        self
    }
    pub fn enabled(mut self, on: bool) -> Self {
        self.enabled = on;
        self
    }
    /// Shown only when (QML's `visible:`): a hidden row is left out
    pub fn visible(mut self, on: bool) -> Self {
        self.visible = on;
        self
    }
    pub fn width(mut self, w: f32) -> Self {
        self.width = w;
        self
    }
    pub fn id(mut self, id: String) -> Self {
        self.id = id;
        self
    }
    pub fn data(mut self, d: Vec<Opt>) -> Self {
        self.data = d;
        self
    }
    pub fn num(mut self, n: f32) -> Self {
        self.num = n;
        self
    }
    pub fn image(mut self, i: Image) -> Self {
        self.image = Some(i);
        self
    }
    pub fn text_value(mut self, t: impl Into<String>) -> Self {
        self.text = t.into();
        self
    }

    // Controls
    pub fn switch(mut self, on: bool, id: String) -> Self {
        self.control = "switch";
        self.on = on;
        self.id = id;
        self
    }
    pub fn slider(mut self, value: f32, from: f32, to: f32, step: f32, id: String) -> Self {
        self.control = "slider";
        (self.num, self.from, self.to, self.step) = (value, from, to, step);
        if self.width == 0.0 {
            self.width = 220.0;
        }
        self.id = id;
        self
    }
    /// A slider with a word under each end (WordSlider.qml)
    pub fn words(mut self, low: &str, high: &str) -> Self {
        self.low = low.into();
        self.high = high.into();
        self
    }
    pub fn segmented(mut self, options: &[&str], index: i32, id: String) -> Self {
        self.control = "segmented";
        self.opts = options.iter().map(|o| Opt::new(*o)).collect();
        self.index = index;
        self.id = id;
        self
    }
    /// Segments that can't be chosen
    pub fn off(mut self, which: &[usize]) -> Self {
        for i in which {
            if let Some(o) = self.opts.get_mut(*i) {
                o.off = true;
            }
        }
        self
    }
    /// A pop-up list (Choice.qml / Dropdown.qml): it opens the window's menu
    /// A pop-up button (Dropdown.qml: style 8; closed, Up and Down step
    /// through the options; its list 36/28 px a row, at most 280 tall). A
    /// page's Choice.qml (its list in the page's ActionMenu) is `.menu_choice()`
    pub fn choice(mut self, options: &[String], index: i32, id: String) -> Self {
        self.control = "choice";
        self.opts = options.iter().map(|o| Opt::new(o.clone())).collect();
        self.index = index;
        self.id = id;
        self.style |= 8;
        self
    }
    /// Choice.qml rather than Dropdown.qml (see `choice`)
    pub fn menu_choice(mut self) -> Self {
        self.style &= !8;
        self
    }
    pub fn placeholder(mut self, p: impl Into<String>) -> Self {
        self.placeholder = p.into();
        self
    }
    /// One button (SettingsButton.qml); `.primary()`, `.danger()`, `.minor()`
    pub fn button(mut self, text: impl Into<String>, id: String) -> Self {
        self.control = "button";
        self.text = text.into();
        self.id = id;
        self
    }
    pub fn primary(mut self) -> Self {
        self.style = 1;
        self
    }
    pub fn danger(mut self) -> Self {
        self.style = 2;
        self
    }
    pub fn minor(mut self) -> Self {
        self.style = 3;
        self
    }
    /// A button 26 px tall in Glass (the QML's small inline buttons: the
    /// dock's Add, Clear all): carried in `secret`, which a button row
    /// doesn't use otherwise
    pub fn compact(mut self) -> Self {
        self.secret = true;
        self
    }
    /// A red text link for a button (focus.qml's Delete)
    pub fn danger_link(mut self) -> Self {
        self.style = 5;
        self
    }
    /// The whole row at half when it can't be used
    pub fn faded(mut self, on: bool) -> Self {
        self.faded = on;
        self
    }
    /// A text link for a button (no background, the accent's ink)
    pub fn text_link(mut self) -> Self {
        self.style = 4;
        self
    }
    pub fn busy(mut self, b: bool) -> Self {
        self.busy = b;
        self
    }
    /// Several buttons: the action gets the index (an Opt's `on`: busy; `off`: disabled)
    pub fn buttons(mut self, b: Vec<Opt>, id: String) -> Self {
        self.control = "buttons";
        self.opts = b;
        self.id = id;
        self
    }
    /// A text field: the action gets the text (`i` 0 typing, 1 committed)
    pub fn field(mut self, text: impl Into<String>, placeholder: impl Into<String>, id: String) -> Self {
        self.control = "field";
        self.text = text.into();
        self.placeholder = placeholder.into();
        if self.width == 0.0 {
            self.width = 220.0;
        }
        self.id = id;
        self
    }
    pub fn secret(mut self) -> Self {
        self.secret = true;
        self
    }
    /// A path with Choose… (PathField.qml): the action gets the path
    /// (`i` 1); Choose… opens a file chooser (`Page::path_pick`)
    pub fn path(mut self, text: impl Into<String>, placeholder: impl Into<String>, id: String) -> Self {
        self.control = "path";
        self.text = text.into();
        self.placeholder = placeholder.into();
        self.id = id;
        self
    }
    pub fn chips(mut self, chips: Vec<Opt>, id: String) -> Self {
        self.control = "chips";
        self.opts = chips;
        self.id = id;
        self
    }
    /// Chips that wrap onto more lines within the row's `width` (a QML
    /// Flow): each chip's line in its `num` (Slint has no flow layout; the
    /// chips' widths are estimated as SChip draws them)
    pub fn wrap(mut self, material: bool) -> Self {
        let room = if self.width > 0.0 { self.width } else { 320.0 };
        let (mut line, mut x) = (0.0f32, 0.0f32);
        for o in &mut self.opts {
            let n = o.text.chars().count() as f32;
            let w = if material { n * 7.4 + if o.on { 50.0 } else { 32.0 } } else { n * 6.6 + 20.0 };
            if x > 0.0 && x + w > room {
                line += 1.0;
                x = 0.0;
            }
            o.num = line;
            x += w + 6.0;
        }
        // (how many lines)
        self.num = line + 1.0;
        self.style |= 2;
        self
    }
    /// Chips filled in the accent when on (Chip.qml `solid`); else an
    /// accent tint with an accent edge (Glass)
    pub fn solid(mut self) -> Self {
        self.style |= 1;
        self
    }
    pub fn swatches(mut self, s: Vec<Opt>, id: String) -> Self {
        self.control = "swatches";
        self.opts = s;
        self.id = id;
        self
    }
    /// A value on the right (read only)
    pub fn shows(mut self, v: impl Into<String>) -> Self {
        self.control = "value";
        self.value = v.into();
        self
    }
    pub fn spinner(mut self) -> Self {
        self.control = "spinner";
        self
    }
    /// A page group's own control on the right (settings-<group>.slint's
    /// <Group>Ctl, `r.sub`)
    pub fn ctl(mut self, group: &str, sub: &str, id: String) -> Self {
        self.control = "custom";
        self.group = group.into();
        self.sub = sub.into();
        self.id = id;
        self
    }

    fn to_ui(&self) -> ui::SetRow {
        ui::SetRow {
            // (a link with no action of its own goes to its page)
            id: if self.kind == Kind::Link && self.id.is_empty() { format!("go:{}\t{}", self.page, self.target).into() } else { self.id.as_str().into() },
            kind: match self.kind {
                Kind::Row => "row",
                Kind::Link => "link",
                Kind::Text => "text",
                Kind::Custom => "custom",
            }
            .into(),
            label: soft_breaks(&self.label).as_ref().into(),
            detail: soft_breaks(&self.detail).as_ref().into(),
            icon: ic(&self.icon),
            tone: self.tone,
            value: self.value.as_str().into(),
            control: self.control.into(),
            on: self.on,
            enabled: self.enabled,
            num: self.num,
            from: self.from,
            to: self.to,
            step: self.step,
            low: self.low.as_str().into(),
            high: self.high.as_str().into(),
            index: self.index,
            opts: opts(&self.opts),
            text: self.text.as_str().into(),
            placeholder: self.placeholder.as_str().into(),
            secret: self.secret,
            width: self.width,
            style: self.style,
            busy: self.busy,
            flash: self.flash,
            faded: self.faded,
            group: self.group.as_str().into(),
            sub: self.sub.as_str().into(),
            data: opts(&self.data),
            image: self.image.clone().unwrap_or_default(),
            came: false, // (Pages::show says)
            went: false,
        }
    }
}

// ── Blocks ──────────────────────────────────────────────────────────────

#[derive(Clone, Debug, Default, PartialEq)]
pub enum BKind {
    #[default]
    Group,
    Heading,
    More,
    Text,
    Custom,
}

#[derive(Clone, Default)]
pub struct Block {
    pub kind: BKind,
    pub id: String,
    pub title: String,
    pub footer: String,
    pub text: String,
    pub dim: bool,
    pub on: bool,
    pub flash: bool,
    pub rows: Vec<Row>,
    pub group: String,
    pub sub: String,
    pub data: Vec<Opt>,
    pub num: f32,
    pub image: Option<Image>,
    /// inside a closed More options (search opens it)
    pub folded: bool,
    /// the space above it, when not the page's own (22)
    pub above: Option<f32>,
    /// shown in a popover of its own by the control that opened it (a
    /// QQC.Popup in the QML), not on the page (lib.rs `sync_popover`)
    pub popover: bool,
}

impl Block {
    pub fn footer(&mut self, f: impl Into<String>) -> &mut Self {
        self.footer = f.into();
        self
    }
    /// Its rows can't be used now (QML: `enabled: false; opacity: 0.45`)
    pub fn dim(&mut self, d: bool) -> &mut Self {
        self.dim = d;
        self
    }
    /// A row (left out when it isn't `visible`)
    pub fn row(&mut self, r: Row) -> &mut Self {
        if r.visible {
            self.rows.push(r);
        }
        self
    }
    pub fn data(&mut self, d: Vec<Opt>) -> &mut Self {
        self.data = d;
        self
    }
    pub fn num(&mut self, n: f32) -> &mut Self {
        self.num = n;
        self
    }
    /// Shown in a popover by the control that asked (SBus.anchor), not on the page
    pub fn popover(&mut self) -> &mut Self {
        self.popover = true;
        self
    }
    pub fn id(&mut self, id: String) -> &mut Self {
        self.id = id;
        self
    }
    pub fn text(&mut self, t: impl Into<String>) -> &mut Self {
        self.text = t.into();
        self
    }
    pub fn image(&mut self, i: Image) -> &mut Self {
        self.image = Some(i);
        self
    }
    pub fn title(&mut self, t: impl Into<String>) -> &mut Self {
        self.title = t.into();
        self
    }
    pub fn above(&mut self, a: f32) -> &mut Self {
        self.above = Some(a);
        self
    }
}

/// A page being built
#[derive(Default)]
pub struct Page {
    /// a subpage's title (QML's pageTitle), shown after its section's name
    pub title: String,
    pub blocks: Vec<Block>,
    /// inside a More options that's closed (its blocks are kept, hidden,
    /// so a search can find and open it)
    folding: bool,
    /// the key of the More options being built
    more_key: String,
    /// a part being built (its rows search finds under its heading)
    part: String,
}

impl Page {
    fn push(&mut self, mut b: Block) -> &mut Block {
        b.folded = self.folding;
        self.blocks.push(b);
        self.blocks.last_mut().unwrap()
    }
    /// A group (Group.qml): its caption ("" none); a group with no rows on
    /// show folds to nothing
    pub fn group(&mut self, title: impl Into<String>) -> &mut Block {
        self.push(Block { kind: BKind::Group, title: title.into(), ..Default::default() })
    }
    /// A paragraph between the groups
    pub fn text(&mut self, t: impl Into<String>) -> &mut Block {
        self.push(Block { kind: BKind::Text, text: t.into(), ..Default::default() })
    }
    /// A page group's own view (settings-<group>.slint's <Group>Block, `b.sub`)
    pub fn custom(&mut self, group: &str, sub: &str) -> &mut Block {
        self.push(Block { kind: BKind::Custom, group: group.into(), sub: sub.into(), ..Default::default() })
    }
    /// MoreOptions.qml: the button, and whether what follows shows. Closed
    /// each time the page opens. Call `end_more` after its blocks.
    ///   `p.more(cx); …groups…; p.end_more();`
    pub fn more(&mut self, cx: &mut Ctx) -> bool {
        let n = self.blocks.iter().filter(|b| b.kind == BKind::More).count();
        let key = format!("more:{}:{}:{n}", cx.page, self.part);
        let open = cx.local_b(&key);
        let k = key.clone();
        let id = cx.on(move |cx, _| {
            let v = cx.local_b(&k);
            cx.local_set(&k, !v);
        });
        self.push(Block { kind: BKind::More, id, on: open, text: key.clone(), ..Default::default() });
        self.folding = !open;
        self.more_key = key;
        open
    }
    pub fn end_more(&mut self) {
        self.folding = false;
    }
    /// Another page's settings as a part of this one (PagePart.qml): its
    /// heading, then what `f` builds
    pub fn part(&mut self, cx: &mut Ctx, title: &str, f: impl FnOnce(&mut Ctx, &mut Page)) {
        if !title.is_empty() {
            self.push(Block { kind: BKind::Heading, title: title.into(), ..Default::default() });
        }
        let was = std::mem::replace(&mut self.part, title.to_string());
        let first = self.blocks.len();
        f(cx, self);
        self.end_more();
        self.part = was;
        // (the part's first block sits closer under its heading)
        if !title.is_empty() {
            if let Some(b) = self.blocks.get_mut(first) {
                if b.above.is_none() {
                    b.above = Some(if cx.material { 12.0 } else { 10.0 });
                }
            }
        }
    }
    /// The key of the More options the target row is in, if it's folded
    pub fn folded_key_of(&self, target: &str) -> Option<String> {
        let mut key: Option<String> = None;
        for b in &self.blocks {
            if b.kind == BKind::More {
                key = if b.on { None } else { Some(b.text.clone()) };
                continue;
            }
            if !b.folded {
                key = None;
            }
            let hit = b.title == target || b.rows.iter().any(|r| r.label == target);
            if hit {
                return if b.folded { key } else { None };
            }
        }
        None
    }
    /// Mark the row or block called `target` (a search landed there);
    /// false when there's none on show
    pub fn mark(&mut self, target: &str) -> bool {
        for b in self.blocks.iter_mut().filter(|b| !b.folded) {
            if let Some(r) = b.rows.iter_mut().find(|r| r.label == target) {
                r.flash = true;
                return true;
            }
            // (a section by its name, from a link or a search: the whole
            // group marked, its title just below the header, #293)
            if b.title == target {
                b.flash = true;
                return true;
            }
        }
        false
    }

    /// The blocks on show, with the space above each
    pub fn shown(&self, material: bool) -> Vec<&Block> {
        let mut out: Vec<&Block> = Vec::new();
        for b in &self.blocks {
            if b.folded || b.popover || (b.kind == BKind::Group && b.rows.is_empty()) {
                continue;
            }
            out.push(b);
        }
        let _ = material;
        out
    }
}

/// The page as Slint's blocks: (block, its rows)
pub fn to_ui(page: &Page, material: bool) -> Vec<(ui::SBlock, Vec<ui::SetRow>)> {
    let shown = page.shown(material);
    let mut out = Vec::new();
    for (i, b) in shown.iter().enumerate() {
        let above = if i == 0 { 0.0 } else { b.above.unwrap_or(22.0) };
        let rows: Vec<ui::SetRow> = b.rows.iter().map(Row::to_ui).collect();
        out.push((
            ui::SBlock {
                kind: match b.kind {
                    BKind::Group => "group",
                    BKind::Heading => "heading",
                    BKind::More => "more",
                    BKind::Text => "text",
                    BKind::Custom => "custom",
                }
                .into(),
                id: b.id.as_str().into(),
                title: b.title.as_str().into(),
                footer: b.footer.as_str().into(),
                text: b.text.as_str().into(),
                dim: b.dim,
                on: b.on,
                above,
                flash: b.flash,
                rows: ModelRc::default(),
                group: b.group.as_str().into(),
                sub: b.sub.as_str().into(),
                data: opts(&b.data),
                num: b.num,
                image: b.image.clone().unwrap_or_default(),
                came: false,
                went: false,
            },
            rows,
        ));
    }
    out
}

/// The page's popover block, if it has one open (Block::popover), as Slint's
pub fn popover_ui(page: &Page) -> Option<ui::SBlock> {
    let b = page.blocks.iter().find(|b| b.popover && !b.folded)?;
    Some(ui::SBlock {
        kind: "custom".into(),
        id: b.id.as_str().into(),
        title: b.title.as_str().into(),
        text: b.text.as_str().into(),
        on: b.on,
        group: b.group.as_str().into(),
        sub: b.sub.as_str().into(),
        data: opts(&b.data),
        num: b.num,
        image: b.image.clone().unwrap_or_default(),
        ..Default::default()
    })
}

/// The page's choices that are Dropdown.qml's (Row::choice's style 8)
pub fn dropdowns(page: &Page) -> std::collections::HashSet<String> {
    // (biometrics' finger Dropdown sits in a custom row of its own: pick-add)
    page.blocks.iter().flat_map(|b| b.rows.iter()).filter(|r| (r.control == "choice" || r.sub == "pick-add") && r.style & 8 != 0).map(|r| r.id.clone()).collect()
}

/// The menus of a page's choices (id -> their items), with the ones pages registered
pub fn menus(page: &Page, extra: &HashMap<String, Vec<MenuItem>>) -> HashMap<String, Vec<MenuItem>> {
    let mut m = extra.clone();
    for b in &page.blocks {
        for r in &b.rows {
            if r.control == "choice" {
                m.insert(r.id.clone(), r.opts.iter().enumerate().map(|(i, o)| MenuItem::new(o.text.clone()).checked(i as i32 == r.index).enabled(!o.off)).collect());
            }
        }
    }
    m
}

/// The window's models, kept between builds: blocks and rows changed in
/// place, so a control being dragged or typed in keeps its state, and a
/// group appearing or going (a switch that shows more, More options) adds
/// or removes only its own elements, not the whole page's
#[derive(Default)]
pub struct Models {
    pub blocks: Rc<VecModel<ui::SBlock>>,
}

/// What a block is, to find it again among the next build's
type BlockKey = (SharedString, SharedString, SharedString, SharedString);
fn block_key(b: &ui::SBlock) -> BlockKey {
    (b.kind.clone(), b.group.clone(), b.sub.clone(), b.title.clone())
}
/// A block, to find it again on its page: a group without a title is known
/// by its first row (pages have several, and one was taken for another: its
/// rows looked new after every change and blinked; 24 Dec)
type BlockId = (BlockKey, SharedString);
fn block_id(b: &ui::SBlock, first: Option<&ui::SetRow>) -> BlockId {
    (block_key(b), if b.title.is_empty() { first.map(|r| r.label.clone()).unwrap_or_default() } else { SharedString::default() })
}
/// Each key and which one it is, where there are several the same
fn numbered<K: PartialEq>(ks: impl IntoIterator<Item = K>) -> Vec<(K, usize)> {
    let mut out: Vec<(K, usize)> = Vec::new();
    for k in ks {
        let n = out.iter().filter(|(x, _)| *x == k).count();
        out.push((k, n));
    }
    out
}
/// What a row is, to find it again when its group gains or loses rows
type RowKey = (SharedString, SharedString, SharedString, SharedString);
fn row_key(r: &ui::SetRow) -> RowKey {
    (r.kind.clone(), r.label.clone(), r.control.clone(), r.sub.clone())
}

/// A row as built now, given the one on show: its lists kept (see `keep`)
fn merge_row(old: &ui::SetRow, mut r: ui::SetRow) -> ui::SetRow {
    // (a row's options and pictures are lists of their own: made anew on
    // every build, they'd compare different every time and every segment,
    // chip and thumbnail would be made again; the old lists are kept,
    // changed in place)
    r.opts = keep(&old.opts, r.opts);
    r.data = keep(&old.data, r.data);
    r
}

/// A block's rows as built now, into the rows on show
fn merge_rows(old: &ModelRc<ui::SetRow>, rows: Vec<ui::SetRow>) -> ModelRc<ui::SetRow> {
    match old.as_any().downcast_ref::<VecModel<ui::SetRow>>() {
        Some(vm) => {
            sync(vm, rows, row_key, merge_row);
            old.clone()
        }
        None => ModelRc::new(VecModel::from(rows)),
    }
}

/// `m` brought to `new`: by position when the count is the same (a row
/// whose label changed stays the same element), else matched by `key`
/// (what went is removed, what's new inserted where it belongs, what
/// stayed kept); `merge` gives a kept row's new data from its old
pub fn sync<T: Clone + PartialEq + 'static, K: PartialEq + Clone>(m: &VecModel<T>, new: Vec<T>, key: impl Fn(&T) -> K, merge: impl Fn(&T, T) -> T) {
    if m.row_count() == new.len() {
        for (i, v) in new.into_iter().enumerate() {
            let Some(old) = m.row_data(i) else { continue };
            let v = merge(&old, v);
            if old != v {
                m.set_row_data(i, v);
            }
        }
        return;
    }
    // (the same key twice: told apart by which one it is)
    let new_keys = numbered(new.iter().map(&key));
    let mut old_keys = numbered((0..m.row_count()).filter_map(|i| m.row_data(i)).map(|v| key(&v)));
    let mut i = 0;
    while i < old_keys.len() {
        if new_keys.contains(&old_keys[i]) {
            i += 1;
        } else {
            m.remove(i);
            old_keys.remove(i);
        }
    }
    for (want, v) in new.into_iter().enumerate() {
        let k = &new_keys[want];
        match (want..old_keys.len()).find(|&j| old_keys[j] == *k) {
            Some(j) => {
                if j != want {
                    // (moved: taken out and put back, Slint has no move)
                    let o = m.row_data(j).unwrap();
                    m.remove(j);
                    old_keys.remove(j);
                    m.insert(want, o);
                    old_keys.insert(want, k.clone());
                }
                let Some(old) = m.row_data(want) else { continue };
                let v = merge(&old, v);
                if old != v {
                    m.set_row_data(want, v);
                }
            }
            None => {
                m.insert(want, v);
                old_keys.insert(want, k.clone());
            }
        }
    }
}

impl Models {
    /// The page as built now; `fresh`: made anew (a page not on show before)
    pub fn apply(&mut self, new: Vec<(ui::SBlock, Vec<ui::SetRow>)>, fresh: bool) {
        if fresh || self.blocks.row_count() == 0 {
            let blocks: Vec<ui::SBlock> = new
                .into_iter()
                .map(|(mut b, r)| {
                    b.rows = ModelRc::new(VecModel::from(r));
                    b
                })
                .collect();
            self.blocks.set_vec(blocks);
            return;
        }
        // (a new block's rows are a model of their own; a kept block's go
        // into the model it has, by `merge`)
        let placed: Vec<ui::SBlock> = new
            .into_iter()
            .map(|(mut b, r)| {
                b.rows = ModelRc::new(VecModel::from(r));
                b
            })
            .collect();
        sync(&self.blocks, placed, |b| block_id(b, b.rows.row_data(0).as_ref()), |old, mut b| {
            let fresh_rows: Vec<ui::SetRow> = (0..b.rows.row_count()).filter_map(|i| b.rows.row_data(i)).collect();
            b.rows = merge_rows(&old.rows, fresh_rows);
            b.data = keep(&old.data, b.data);
            b
        });
    }
}

/// A list as built now, given the one on show: the one on show when they're
/// the same (so Slint keeps its elements), changed in place when it's ours
/// (a VecModel), else the new one
pub fn keep<T: Clone + PartialEq + 'static>(old: &ModelRc<T>, new: ModelRc<T>) -> ModelRc<T> {
    let same = old.row_count() == new.row_count() && (0..new.row_count()).all(|i| old.row_data(i) == new.row_data(i));
    if same {
        return old.clone();
    }
    if let Some(vm) = old.as_any().downcast_ref::<VecModel<T>>() {
        let n = new.row_count();
        for i in 0..n {
            let v = new.row_data(i).unwrap();
            if i < vm.row_count() {
                if vm.row_data(i).as_ref() != Some(&v) {
                    vm.set_row_data(i, v);
                }
            } else {
                vm.push(v);
            }
        }
        while vm.row_count() > n {
            vm.remove(vm.row_count() - 1);
        }
        return old.clone();
    }
    new
}

/// The pages made so far, each kept with its models. The QML's Loader makes
/// a page anew on every switch; making Slint's elements for a long page is
/// the slow part of a switch here, so a page once made is kept, hidden, and
/// shown again as it is, then brought up to date in place. At most `KEPT`
/// pages; the one shown least recently goes first.
pub struct Pages {
    pub model: Rc<VecModel<ui::SPage>>,
    /// (page id, its models), in the model's order
    kept: Vec<(String, Models)>,
    /// page ids, the most recently shown last
    recent: Vec<String>,
    shown: String,
    /// what a change just brought to the page on show, while it comes in
    /// (24 Dec): its keys, and until when they're marked `came`
    came: Vec<CameKey>,
    came_until: Option<std::time::Instant>,
    /// until when what a change took away is kept, folding up (`went`)
    went_until: Option<std::time::Instant>,
}

/// A group (no row), or a row in one
type CameKey = ((BlockId, usize), Option<(RowKey, usize)>);

fn block_ids(page: &[(ui::SBlock, Vec<ui::SetRow>)]) -> Vec<(BlockId, usize)> {
    numbered(page.iter().map(|(b, rows)| block_id(b, rows.first())))
}

/// Long enough for Ease.settle to come to rest: a build meanwhile (the
/// feed's answer to the same change) must not cut the motion short
const CAME_MS: u64 = 900;

/// How long what went takes to fold up (settings.slint `shut`, 200 ms)
pub const WENT_MS: u64 = 210;

/// `new` with what only `old` has put back where it was, marked `went`.
/// `fresh`: a change by hand just took it away, so all that's gone; else only
/// what's folding up already. By key, and only where the number changed, as
/// `came_keys`. True when there's any.
fn keep_going(old: &[(ui::SBlock, Vec<ui::SetRow>)], new: &mut Vec<(ui::SBlock, Vec<ui::SetRow>)>, fresh: bool) -> bool {
    let mut any = false;
    let had = block_ids(old);
    let now = block_ids(new);
    let mut ids = now.clone();
    let live = old.iter().filter(|(b, _)| !b.went).count();
    let fewer = live > new.len();
    let mut after = 0; // where in `new` the next old block would go
    for (key, (b, rows)) in had.iter().zip(old) {
        if let Some(i) = ids.iter().position(|k| k == key) {
            after = i + 1;
            if b.went {
                continue; // (back meanwhile)
            }
            let keys = numbered(new[i].1.iter().map(row_key));
            let less = rows.iter().filter(|r| !r.went).count() > keys.len();
            let mut at = 0;
            let mut have = keys.clone();
            for (rk, r) in numbered(rows.iter().map(row_key)).into_iter().zip(rows) {
                if let Some(j) = have.iter().position(|k| *k == rk) {
                    at = j + 1;
                } else if r.went || (fresh && less) {
                    new[i].1.insert(at, ui::SetRow { went: true, came: false, ..r.clone() });
                    have.insert(at, rk);
                    at += 1;
                    any = true;
                }
            }
        } else if b.went || (fresh && fewer) {
            let rows = rows.iter().map(|r| ui::SetRow { went: true, came: false, ..r.clone() }).collect();
            new.insert(after, (ui::SBlock { went: true, came: false, ..b.clone() }, rows));
            ids.insert(after, key.clone());
            after += 1;
            any = true;
        }
    }
    any
}

/// The groups and rows in `new` that `old` hadn't. By key, and only where
/// their number changed: a row whose words changed is still that row
fn came_keys(old: &[(ui::SBlock, Vec<ui::SetRow>)], new: &[(ui::SBlock, Vec<ui::SetRow>)]) -> Vec<CameKey> {
    let mut out = Vec::new();
    let had = block_ids(old);
    for (key, (_, rows)) in block_ids(new).into_iter().zip(new) {
        match had.iter().position(|k| *k == key) {
            None if old.len() != new.len() => out.push((key, None)),
            None => {}
            Some(i) if old[i].1.len() != rows.len() => {
                let was = numbered(old[i].1.iter().map(row_key));
                out.extend(numbered(rows.iter().map(row_key)).into_iter().filter(|r| !was.contains(r)).map(|r| (key.clone(), Some(r))));
            }
            Some(_) => {}
        }
    }
    out
}

/// `local`'s note of the keys `once` read since Settings opened
const ONCE_KEYS: &str = "once.keys";

/// Settings opens again: what `once` read is read again when next asked for
pub fn read_again(local: &mut HashMap<String, Value>) {
    local.remove(ONCE_KEYS);
}

/// Whether `once` has to read `key`: nothing there, or only what an earlier
/// opening read
fn unread(local: &HashMap<String, Value>, key: &str) -> bool {
    !local.contains_key(key) || !local.get(ONCE_KEYS).is_some_and(|o| o[key] == true)
}

/// Between an icon's own part of its key and the style it's drawn in
const STYLED: &str = "\n";

/// An icon's last look (`keep_icon`), the same picture as its styled one's
pub fn last_look(key: &str) -> bool {
    key.starts_with("icon:") && !key.contains(STYLED)
}

/// An icon drawn: kept under its key, and as its last look whatever the style
/// (`Ctx::icon` shows that while another style is drawn)
pub fn keep_icon(pictures: &mut HashMap<String, Option<Image>>, key: String, img: Option<Image>) {
    if let (Some((last, _)), Some(_)) = (key.split_once(STYLED), &img) {
        pictures.insert(last.to_string(), img.clone());
    }
    pictures.insert(key, img);
}

pub const KEPT: usize = 8;

impl Default for Pages {
    fn default() -> Self {
        Self { model: Rc::new(VecModel::default()), kept: Vec::new(), recent: Vec::new(), shown: String::new(), came: Vec::new(), came_until: None, went_until: None }
    }
}

impl Pages {
    /// A change the person made on the page on show, before `show` gets the
    /// page as it is after it: what it brings is marked `came`. True when it
    /// brought something. (Never for the feed's own news: the Wi-Fi list
    /// filling itself in doesn't move, 24 Dec.)
    pub fn mark_came(&mut self, page: &str, new: &mut [(ui::SBlock, Vec<ui::SetRow>)], by_hand: bool) -> bool {
        if self.shown != page || self.came_until.is_some_and(|t| std::time::Instant::now() >= t) {
            self.came.clear();
            self.came_until = None;
        }
        let mut brought = false;
        if by_hand && self.shown == page && self.kept.iter().any(|(id, _)| id == page) {
            // (without what's folding up)
            let mut old = self.on_show(page);
            old.retain(|(b, _)| !b.went);
            for (_, rows) in &mut old {
                rows.retain(|r| !r.went);
            }
            let keys = came_keys(&old, new);
            if !keys.is_empty() {
                self.came = keys;
                self.came_until = Some(std::time::Instant::now() + std::time::Duration::from_millis(CAME_MS));
                brought = true;
            }
        }
        if !self.came.is_empty() {
            for (key, (b, rows)) in block_ids(new).into_iter().zip(new.iter_mut()) {
                b.came = self.came.iter().any(|(k, r)| *k == key && r.is_none());
                for (rk, r) in numbered(rows.iter().map(row_key)).into_iter().zip(rows.iter_mut()) {
                    r.came = self.came.iter().any(|(k, w)| *k == key && w.as_ref() == Some(&rk));
                }
            }
        }
        brought
    }

    /// What a change by hand on the page on show took away stays for
    /// `WENT_MS`, folding up (after `mark_came`, which compares the pages as
    /// they are). True when something just started to: `show` again after it
    pub fn mark_went(&mut self, page: &str, new: &mut Vec<(ui::SBlock, Vec<ui::SetRow>)>, by_hand: bool) -> bool {
        let folding = self.went_until.is_some_and(|t| std::time::Instant::now() < t);
        if self.shown != page || !(by_hand || folding) {
            self.went_until = None;
            return false;
        }
        let ended = self.went_until.is_some() && !folding;
        let mut old = self.on_show(page);
        if ended {
            // (folded up: they go now, never a second time)
            old.retain(|(b, _)| !b.went);
            for (_, rows) in &mut old {
                rows.retain(|r| !r.went);
            }
            self.went_until = None;
        }
        let was = old.iter().map(|(b, r)| b.went as usize + r.iter().filter(|r| r.went).count()).sum::<usize>();
        let any = keep_going(&old, new, by_hand);
        let is = new.iter().map(|(b, r)| b.went as usize + r.iter().filter(|r| r.went).count()).sum::<usize>();
        let started = any && is > was;
        if started {
            self.went_until = Some(std::time::Instant::now() + std::time::Duration::from_millis(WENT_MS - 10));
        }
        started
    }

    /// The page's blocks and rows as shown
    fn on_show(&self, page: &str) -> Vec<(ui::SBlock, Vec<ui::SetRow>)> {
        let Some((_, m)) = self.kept.iter().find(|(id, _)| id == page) else { return Vec::new() };
        (0..m.blocks.row_count())
            .filter_map(|i| m.blocks.row_data(i))
            .map(|b| {
                let rows = (0..b.rows.row_count()).filter_map(|i| b.rows.row_data(i)).collect();
                (b, rows)
            })
            .collect()
    }

    /// `page` built anew: shown, its rows changed in place when it was made
    /// before. True when it wasn't the one on show (another page, or new)
    pub fn show(&mut self, page: &str, new: Vec<(ui::SBlock, Vec<ui::SetRow>)>) -> bool {
        let switched = self.shown != page;
        match self.kept.iter().position(|(id, _)| id == page) {
            Some(i) => self.kept[i].1.apply(new, false),
            None => {
                // (room first: the page shown least recently goes)
                while self.kept.len() >= KEPT {
                    let Some(old) = self.recent.iter().find(|id| **id != self.shown).cloned() else { break };
                    self.forget(&old);
                }
                let mut m = Models::default();
                m.apply(new, true);
                let blocks = ModelRc::from(m.blocks.clone());
                self.kept.push((page.to_string(), m));
                self.model.push(ui::SPage { id: page.into(), shown: false, blocks });
            }
        }
        if switched {
            for i in 0..self.model.row_count() {
                let Some(mut r) = self.model.row_data(i) else { continue };
                let want = r.id == page;
                if r.shown != want {
                    r.shown = want;
                    self.model.set_row_data(i, r);
                }
            }
            self.shown = page.to_string();
        }
        self.recent.retain(|id| id != page);
        self.recent.push(page.to_string());
        switched
    }

    fn forget(&mut self, page: &str) {
        if let Some(i) = self.kept.iter().position(|(id, _)| id == page) {
            self.kept.remove(i);
            if i < self.model.row_count() {
                self.model.remove(i);
            }
        }
        self.recent.retain(|id| id != page);
    }

    /// Every page dropped (the window goes, or the look changes)
    pub fn clear(&mut self) {
        self.kept.clear();
        self.recent.clear();
        self.shown.clear();
        self.model.set_vec(Vec::new());
    }

    pub fn ids(&self) -> Vec<String> {
        self.kept.iter().map(|(id, _)| id.clone()).collect()
    }
}

/// A word longer than this is given places to break (`soft_breaks`)
pub const LONG_WORD: usize = 24;

/// Text with zero-width spaces in its long words (a commit hash, a version
/// with its build, a path, a package name), after `/ - _ . + : ,` and at
/// least every 16 characters: Slint's word wrap never breaks inside a word,
/// so one longer than the row's text column ran past it, under the row's
/// buttons or off the card (Software Update, 18 Nov). Shorter words, and
/// everything else, as they were.
pub fn soft_breaks(text: &str) -> std::borrow::Cow<'_, str> {
    if !text.split(char::is_whitespace).any(|w| w.chars().count() > LONG_WORD) {
        return std::borrow::Cow::Borrowed(text);
    }
    let mut out = String::with_capacity(text.len() + 16);
    for (i, word) in text.split(' ').enumerate() {
        if i > 0 {
            out.push(' ');
        }
        if word.chars().count() <= LONG_WORD || word.contains('\n') {
            // (a word spanning a line break: each line's part on its own)
            if word.contains('\n') && word.split('\n').any(|w| w.chars().count() > LONG_WORD) {
                let parts: Vec<String> = word.split('\n').map(|w| soft_breaks(w).into_owned()).collect();
                out.push_str(&parts.join("\n"));
            } else {
                out.push_str(word);
            }
            continue;
        }
        let mut run = 0;
        let n = word.chars().count();
        for (j, c) in word.chars().enumerate() {
            out.push(c);
            run += 1;
            let last = j + 1 == n;
            if !last && ("/-_.+:,".contains(c) || run >= 16) {
                out.push('\u{200B}');
                run = 0;
            }
        }
    }
    std::borrow::Cow::Owned(out)
}

/// A typed path with "~" or "~/…" as the home folder ("~alice/…", someone
/// else's home, is left as typed)
pub fn expand_home(t: &str, home: &str) -> String {
    match t.strip_prefix('~') {
        Some(rest) if !home.is_empty() && (rest.is_empty() || rest.starts_with('/')) => format!("{}{rest}", home.trim_end_matches('/')),
        _ => t.to_string(),
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn long_words_get_places_to_break() {
        use super::soft_breaks;
        // (short words and ordinary sentences: untouched)
        assert_eq!(soft_breaks("Built locally from the branch version."), "Built locally from the branch version.");
        // (a version with its whole commit: breaks after the + and every 16)
        let v = soft_breaks("On Beta: version 0.1.0+1c236def85aff8775a6062089d8595ae1aae8401, from 2026-11-18");
        assert_eq!(v.replace('\u{200B}', ""), "On Beta: version 0.1.0+1c236def85aff8775a6062089d8595ae1aae8401, from 2026-11-18");
        for piece in v.split(|c: char| c == ' ' || c == '\u{200B}') {
            assert!(piece.chars().count() <= 16, "{piece}");
        }
        // (a path: after each slash; lines kept)
        let p = soft_breaks("Saved to\n~/.local/share/tessera/bin/tessera-ui-1c236def");
        assert!(p.contains("~/\u{200B}.\u{200B}local/\u{200B}") && p.contains("Saved to\n"));
        assert_eq!(p.replace('\u{200B}', ""), "Saved to\n~/.local/share/tessera/bin/tessera-ui-1c236def");
    }

    use super::*;
    use serde_json::json;

    #[test]
    fn only_my_own_tilde_is_expanded() {
        assert_eq!(expand_home("~/Pictures", "/home/me"), "/home/me/Pictures");
        assert_eq!(expand_home("~", "/home/me/"), "/home/me");
        assert_eq!(expand_home("~alice/Pictures", "/home/me"), "~alice/Pictures");
        assert_eq!(expand_home("/x/~", "/home/me"), "/x/~");
    }

    #[test]
    fn hidden_rows_and_empty_groups_fold_away() {
        let mut p = Page::default();
        p.group("A").row(Row::new("x").visible(false));
        p.group("B").row(Row::new("y"));
        let ui = to_ui(&p, false);
        assert_eq!(ui.len(), 1);
        assert_eq!(ui[0].0.title, "B");
        assert_eq!(ui[0].0.above, 0.0);
    }

    #[test]
    fn spacing_follows_the_page_and_its_parts() {
        let mut p = Page::default();
        p.group("A").row(Row::new("x"));
        p.blocks.push(Block { kind: BKind::Heading, title: "Dock".into(), ..Default::default() });
        p.group("B").row(Row::new("y")).above(10.0);
        let ui = to_ui(&p, false);
        assert_eq!(ui.iter().map(|b| b.0.above).collect::<Vec<_>>(), [0.0, 22.0, 10.0]);
    }

    #[test]
    fn lists_built_again_are_kept_when_the_same() {
        let old: ModelRc<i32> = ModelRc::new(VecModel::from(vec![1, 2, 3]));
        let kept = keep(&old, ModelRc::new(VecModel::from(vec![1, 2, 3])));
        assert!(kept == old);
        // (changed: the old list changed in place, still the same list)
        let kept = keep(&old, ModelRc::new(VecModel::from(vec![1, 5])));
        assert!(kept == old);
        assert_eq!((0..old.row_count()).filter_map(|i| old.row_data(i)).collect::<Vec<_>>(), [1, 5]);
    }

    #[test]
    fn rows_that_stay_keep_their_place_when_others_come_and_go() {
        let m = VecModel::from(vec!["a", "b", "c"]);
        sync(&m, vec!["a", "x", "b", "c"], |v| *v, |_, v| v);
        assert_eq!((0..m.row_count()).filter_map(|i| m.row_data(i)).collect::<Vec<_>>(), ["a", "x", "b", "c"]);
        sync(&m, vec!["a", "c"], |v| *v, |_, v| v);
        assert_eq!((0..m.row_count()).filter_map(|i| m.row_data(i)).collect::<Vec<_>>(), ["a", "c"]);
        // (twice the same key: told apart by which one it is)
        sync(&m, vec!["a", "a", "c"], |v| *v, |_, v| v);
        assert_eq!((0..m.row_count()).filter_map(|i| m.row_data(i)).collect::<Vec<_>>(), ["a", "a", "c"]);
    }

    #[test]
    fn what_a_change_takes_away_folds_up_then_goes() {
        let block = |title: &str, rows: &[&str]| {
            let rows = rows.iter().map(|l| ui::SetRow { label: (*l).into(), ..Default::default() }).collect::<Vec<_>>();
            (ui::SBlock { kind: "group".into(), title: title.into(), ..Default::default() }, rows)
        };
        let say = |v: &[(ui::SBlock, Vec<ui::SetRow>)]| -> Vec<String> { v.iter().flat_map(|(b, r)| r.iter().map(move |r| format!("{}{}{}", b.title, r.label, if r.went { "-" } else { "" }))).collect() };
        let mut p = Pages::default();
        p.show("a", vec![block("A", &["on", "level", "end"]), block("B", &["x"])]);
        // by hand: the row stays in its place, going
        let mut new = vec![block("A", &["on", "end"]), block("B", &["x"])];
        assert!(p.mark_went("a", &mut new, true));
        assert_eq!(say(&new), ["Aon", "Alevel-", "Aend", "Bx"]);
        p.show("a", new);
        // a build meanwhile (still by hand, or news) keeps it, and doesn't start it over
        for by_hand in [true, false] {
            let mut again = vec![block("A", &["on", "end"]), block("B", &["x"])];
            assert!(!p.mark_went("a", &mut again, by_hand));
            assert_eq!(say(&again), ["Aon", "Alevel-", "Aend", "Bx"]);
            p.show("a", again);
        }
        // folded up: gone, though the hand was just there
        p.went_until = Some(std::time::Instant::now() - std::time::Duration::from_millis(1));
        let mut after = vec![block("A", &["on", "end"]), block("B", &["x"])];
        assert!(!p.mark_went("a", &mut after, true));
        assert_eq!(say(&after), ["Aon", "Aend", "Bx"]);
        p.show("a", after);
        // a whole group too; news takes rows away at once
        let mut fewer = vec![block("A", &["on", "end"])];
        assert!(p.mark_went("a", &mut fewer, true));
        assert_eq!(say(&fewer), ["Aon", "Aend", "Bx-"]);
        assert!(fewer[1].0.went);
        let mut q = Pages::default();
        q.show("a", vec![block("A", &["on", "level"])]);
        let mut news = vec![block("A", &["on"])];
        assert!(!q.mark_went("a", &mut news, false));
        assert_eq!(say(&news), ["Aon"]);
    }

    #[test]
    fn what_a_change_brings_comes_in_and_news_does_not() {
        let block = |title: &str, rows: &[&str]| {
            let rows = rows.iter().map(|l| ui::SetRow { label: (*l).into(), ..Default::default() }).collect::<Vec<_>>();
            (ui::SBlock { kind: "group".into(), title: title.into(), ..Default::default() }, rows)
        };
        let came = |v: &[(ui::SBlock, Vec<ui::SetRow>)]| -> Vec<String> {
            let mut out = Vec::new();
            for (b, rows) in v {
                if b.came {
                    out.push(b.title.to_string());
                }
                out.extend(rows.iter().filter(|r| r.came).map(|r| r.label.to_string()));
            }
            out
        };
        let mut p = Pages::default();
        p.show("a", vec![block("A", &["on"])]);
        // (a switch brings a row; the row above it is as it was)
        let mut new = vec![block("A", &["on", "level"])];
        assert!(p.mark_came("a", &mut new, true));
        assert_eq!(came(&new), ["level"]);
        p.show("a", new);
        // (the feed answers meanwhile: still coming in, not started again)
        let mut again = vec![block("A", &["on", "level"])];
        assert!(!p.mark_came("a", &mut again, false));
        assert_eq!(came(&again), ["level"]);
        p.show("a", again);
        // (rows that arrive by themselves don't move, nor a row reworded)
        p.came.clear();
        let mut news = vec![block("A", &["on", "level", "net"])];
        assert!(!p.mark_came("a", &mut news, false));
        assert!(came(&news).is_empty());
        let mut words = vec![block("A", &["off", "level"])];
        assert!(!p.mark_came("a", &mut words, true));
        assert!(came(&words).is_empty());
        // (More options: whole groups)
        let mut more = vec![block("A", &["on", "level"]), block("B", &["x"])];
        assert!(p.mark_came("a", &mut more, true));
        assert_eq!(came(&more), ["B"]);
        // (groups without a title, as Lock screen's: each compared with
        // itself; Bedside Mode blinked at every switch on the page)
        let lock = |mid: bool, layout: &str| {
            let mut v = vec![block("", &["Layout", "Previews"]), block("", &["Bedside Mode"]), block("", &["Lock now"])];
            v[0].1[0].detail = layout.into();
            if mid {
                v.insert(1, block("", &["Weather", "Battery"]));
            }
            v
        };
        let mut q = Pages::default();
        q.show("lock", lock(false, "a"));
        let mut toggled = lock(false, "b");
        assert!(!q.mark_came("lock", &mut toggled, true));
        assert!(came(&toggled).is_empty());
        q.show("lock", toggled);
        let mut mid = lock(true, "b");
        assert!(q.mark_came("lock", &mut mid, true));
        assert_eq!(mid.iter().map(|(b, _)| b.came).collect::<Vec<_>>(), [false, true, false, false]);
        // (another page: nothing carries over)
        let mut other = vec![block("B", &["x"])];
        assert!(!p.mark_came("b", &mut other, true));
        assert!(came(&other).is_empty());
    }

    #[test]
    fn rows_alike_have_lists_of_their_own() {
        let buttons = |down: bool| opts(&[Opt::new("Up"), Opt::new("Down").off(!down)]);
        let (a, b) = (buttons(true), buttons(true));
        // (the first row becomes the last one: its Down greys, only its own)
        let a2 = keep(&a, buttons(false));
        assert!(a2.row_data(1).unwrap().off);
        assert!(!b.row_data(1).unwrap().off);
        assert!(!buttons(true).row_data(1).unwrap().off);
    }

    #[test]
    fn a_page_built_again_the_same_keeps_every_list() {
        let page = || {
            let mut p = Page::default();
            p.custom("g", "view").data(vec![Opt::new("One"), Opt::new("Two")]);
            p.group("Apps").row(Row::new("a").buttons(vec![btn("Up"), btn("Down")], "x".into()));
            to_ui(&p, false)
        };
        let mut m = Models::default();
        m.apply(page(), true);
        let before: Vec<ui::SBlock> = m.blocks.iter().collect();
        m.apply(page(), false);
        // (equal: the very same lists, so nothing is made again)
        assert!(m.blocks.iter().collect::<Vec<_>>() == before);
        assert!(before.iter().all(|b| b.rows.row_count() + b.data.row_count() > 0));
    }

    #[test]
    fn what_was_read_shows_until_it_is_read_again() {
        let mut local = HashMap::new();
        assert!(unread(&local, "k"));
        local.insert("k".to_string(), json!("old"));
        local.insert(ONCE_KEYS.to_string(), json!({"k": true}));
        assert!(!unread(&local, "k"));
        // (opened again: read once more, the old value still there meanwhile)
        read_again(&mut local);
        assert!(unread(&local, "k"));
        assert_eq!(local["k"], "old");
        // (dropped on purpose: read again)
        local.insert(ONCE_KEYS.to_string(), json!({"k": true}));
        local.remove("k");
        assert!(unread(&local, "k"));
    }

    #[test]
    fn an_icon_in_another_style_leaves_its_last_look() {
        let mut pics = HashMap::new();
        keep_icon(&mut pics, format!("icon:/a.svg@32:true{STYLED}light"), Some(Image::default()));
        assert!(pics["icon:/a.svg@32:true"].is_some());
        assert_eq!(pics.keys().filter(|k| last_look(k)).count(), 1);
        // (one that can't be drawn leaves the last one)
        keep_icon(&mut pics, format!("icon:/a.svg@32:true{STYLED}dark"), None);
        assert!(pics["icon:/a.svg@32:true"].is_some());
        assert!(pics[&format!("icon:/a.svg@32:true{STYLED}dark")].is_none());
    }

    #[test]
    fn pages_are_kept_and_the_oldest_goes() {
        let mut p = Pages::default();
        assert!(p.show("a", vec![]));
        assert!(!p.show("a", vec![]));
        for i in 0..KEPT + 2 {
            p.show(&format!("p{i}"), vec![]);
        }
        assert_eq!(p.ids().len(), KEPT);
        assert!(!p.ids().contains(&"a".to_string()));
        let shown: Vec<bool> = (0..p.model.row_count()).filter_map(|i| p.model.row_data(i)).map(|r| r.shown).collect();
        assert_eq!(shown.iter().filter(|s| **s).count(), 1);
    }

    #[test]
    fn a_search_finds_rows_in_closed_more_options() {
        let mut p = Page::default();
        p.group("A").row(Row::new("x"));
        p.blocks.push(Block { kind: BKind::More, text: "more:k".into(), ..Default::default() });
        p.folding = true;
        p.group("Hidden").row(Row::new("Deep"));
        p.end_more();
        assert_eq!(p.folded_key_of("Deep"), Some("more:k".into()));
        assert_eq!(p.folded_key_of("x"), None);
        assert!(!p.mark("Deep"));
        assert!(p.mark("x"));
        assert_eq!(to_ui(&p, false).len(), 2);
        // (a section by its name: the group itself, not its first row; #293)
        let mut q = Page::default();
        q.group("Windows, Stages and Overview").row(Row::new("Choose app"));
        assert!(q.mark("Windows, Stages and Overview"));
        assert!(q.blocks[0].flash && !q.blocks[0].rows[0].flash);
    }
}
