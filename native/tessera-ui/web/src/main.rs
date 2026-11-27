//! tessera-web: Tessera's quick-look browser. One window (a normal Wayland
//! toplevel, app id `tessera-web`), a bar drawn in GTK in the shell's look
//! (back, forward, reload, the address pill, reading mode, "Open in your
//! browser", a menu), and WebKitGTK 6 under it in its own process with
//! WebKit's web-process sandbox on: a page can never take the shell down.
//! Not a main browser: a few tabs (src/tabs.rs: the strip shows with two
//! or more), no extensions, sync or passwords. A quick look closes on Esc;
//! kept open (the pin, Ctrl+K) it's an app window of class
//! tessera-web-kept that Esc doesn't close, and the shell's links come to it
//! as tabs (src/single.rs); a kept window that never got to close is offered
//! back once ("Reopen last tabs": src/session.rs).
//!
//! The shell starts it for Circle to Search's "Search the web" (--lens,
//! --from), links (AI sources, web results, notifications, weather, the bug
//! report page), Wi-Fi sign-in pages (--portal), Quick Look (--quicklook) and
//! account sign-in (--signin/--done); the options are the contract with it
//! (src/args.rs, `tessera-web --help`). When this isn't installed or can't
//! start (exit 1), the shell opens the default browser instead.
//!
//! --render draws a page out of sight for a picture of it (src/render.rs):
//! Search's live web results, desktop web clips. With --keep (Search's), the
//! page stays loaded, hidden, and Search's Expand moves it into this
//! program's window as it is (`adopt`): the hand-off never loads it again.
//!
//! Its data: $XDG_DATA_HOME/tessera/web (site data: cookies, storage; and
//! history.json, the address field's local history: never sent anywhere),
//! $XDG_CACHE_HOME/tessera/web (the web cache, the compiled ad blocker).
//! Settings → Default Apps and the bar's menu clear them.

mod args;
mod history;
mod html;
mod keys;
mod lens;
mod nav;
mod perms;
mod place;
mod quirk;
mod render;
mod serp;
mod session;
mod single;
mod tabs;
mod theme;

use args::{Args, Mode, Parsed, Place, Rect};
use gtk4 as gtk;
use gtk::{gdk, gio, glib, pango};
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::path::PathBuf;
use std::rc::{Rc, Weak};
use std::time::Duration;
use webkit6::prelude::*;
use webkit6::{NavigationPolicyDecision, NetworkSession, PolicyDecision, PolicyDecisionType, ResponsePolicyDecision, UserContentManager, WebView};

/// The ad and tracker blocker's list (WebKit content-blocker rules: well
/// known ad and tracking hosts when a page loads them from elsewhere, and
/// the usual ad slots hidden). Compiled by WebKit at first start (and again
/// when it changes) into the cache folder.
const BLOCKLIST: &str = include_str!("blocklist.json");
const READER_JS: &str = include_str!("reader.js");

/// The page's selected text, told to this program as it changes (in a
/// script world of its own: the page can't see or fake it), for the
/// menu's "Search Google for “…”"
const SELECTION_WORLD: &str = "tessera-selection";
const SELECTION_HANDLER: &str = "tesseraSelection";
const SELECTION_JS: &str = r#"(function () {
  var t = null;
  document.addEventListener('selectionchange', function () {
    clearTimeout(t);
    t = setTimeout(function () {
      var s = String(window.getSelection() || '').slice(0, 2000);
      try { window.webkit.messageHandlers.tesseraSelection.postMessage(s); } catch (e) {}
    }, 120);
  });
})();"#;

fn data_dir() -> PathBuf {
    tessera_core::util::xdg("XDG_DATA_HOME", ".local/share").join("tessera/web")
}

fn cache_dir() -> PathBuf {
    tessera_core::util::xdg("XDG_CACHE_HOME", ".cache").join("tessera/web")
}

/// A name for the blocker's list that changes when the list does (FNV-1a)
fn filter_id() -> String {
    let mut h: u64 = 0xcbf29ce484222325;
    for b in BLOCKLIST.bytes() {
        h ^= b as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    format!("tessera-blocklist-{h:016x}")
}

fn version() -> String {
    let channel = option_env!("TESSERA_BUILD_CHANNEL").filter(|s| !s.is_empty()).unwrap_or("local build");
    let commit = option_env!("TESSERA_BUILD_COMMIT").map(|c| &c[..c.len().min(7)]).filter(|s| !s.is_empty());
    let variant = option_env!("TESSERA_BUILD_VARIANT").filter(|s| !s.is_empty());
    let mut parts = vec![channel.to_string()];
    parts.extend(commit.map(str::to_string));
    parts.extend(variant.map(str::to_string));
    format!("tessera-web {} ({})", env!("CARGO_PKG_VERSION"), parts.join(", "))
}

fn now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

/// One JSON line on stdout (the answering modes: --signin, --portal)
fn emit(v: serde_json::Value) {
    use std::io::Write;
    let mut o = std::io::stdout().lock();
    let _ = writeln!(o, "{v}");
    let _ = o.flush();
}

/// Run a command and forget it (waited for on a thread: no zombies)
fn detach(cmd: &str, args: &[&str]) {
    let mut c = std::process::Command::new(cmd);
    c.args(args).stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null());
    if let Ok(mut child) = c.spawn() {
        std::thread::spawn(move || {
            let _ = child.wait();
        });
    }
}

/// "Open in your browser": Settings → Default Apps' browser when one is
/// chosen (a command line), else the system's default (xdg-open)
fn open_in_browser(uri: &str) {
    let cfg = tessera_core::theme::read_json();
    let chosen = cfg["defaultApps"]["browser"].as_str().unwrap_or("").trim().to_string();
    if chosen.is_empty() {
        detach("xdg-open", &[uri]);
    } else {
        detach("sh", &["-c", &format!("{chosen} \"$1\""), "sh", uri]);
    }
}

/// Where a download goes: the Downloads folder, a name not taken yet
fn download_path(name: &str) -> PathBuf {
    let dir = tessera_core::util::user_dir("DOWNLOAD", "Downloads");
    let clean: String = name.chars().map(|c| if c == '/' || c == '\0' { '_' } else { c }).collect();
    let clean = clean.trim_start_matches('.').trim();
    let clean = if clean.is_empty() { "download" } else { clean };
    let first = dir.join(clean);
    if !first.exists() {
        return first;
    }
    let (stem, ext) = match clean.rsplit_once('.') {
        Some((s, e)) if !s.is_empty() => (s.to_string(), format!(".{e}")),
        _ => (clean.to_string(), String::new()),
    };
    (2..1000).map(|i| dir.join(format!("{stem} ({i}){ext}"))).find(|p| !p.exists()).unwrap_or(first)
}

/// The Lens picture as the pill's thumbnail: its middle square (it's
/// covered, as Circle to Search's picture lands), `px` across
fn thumb_texture(p: &std::path::Path, px: i32) -> Option<gdk::Texture> {
    use gtk::gdk_pixbuf::Pixbuf;
    let (_, w, h) = Pixbuf::file_info(p)?;
    if w <= 0 || h <= 0 || px <= 0 {
        return None;
    }
    let k = px as f64 / w.min(h) as f64;
    let (sw, sh) = (((w as f64 * k).round() as i32).max(px), ((h as f64 * k).round() as i32).max(px));
    let full = Pixbuf::from_file_at_scale(p, sw, sh, false).ok()?;
    let square = full.new_subpixbuf((sw - px) / 2, (sh - px) / 2, px, px);
    Some(gdk::Texture::for_pixbuf(&square))
}

fn icon(names: &[&str]) -> gtk::Image {
    gtk::Image::from_gicon(&gio::ThemedIcon::from_names(names))
}

fn icon_button(names: &[&str], tip: &str) -> gtk::Button {
    let b = gtk::Button::new();
    b.set_child(Some(&icon(names)));
    b.set_tooltip_text(Some(tip));
    b.set_focus_on_click(false);
    b.set_valign(gtk::Align::Center);
    b
}

const BACK: &[&str] = &["go-previous-symbolic", "pan-start-symbolic"];
const FORWARD: &[&str] = &["go-next-symbolic", "pan-end-symbolic"];
const RELOAD: &[&str] = &["view-refresh-symbolic"];
const STOP: &[&str] = &["process-stop-symbolic", "window-close-symbolic"];
const SEARCH: &[&str] = &["system-search-symbolic", "edit-find-symbolic"];
const SECURE: &[&str] = &["channel-secure-symbolic", "security-high-symbolic", "system-lock-screen-symbolic"];
const READER: &[&str] = &["view-reader-symbolic", "format-justify-left-symbolic", "text-x-generic-symbolic"];
const BROWSER: &[&str] = &["web-browser-symbolic", "applications-internet-symbolic", "emblem-shared-symbolic"];
const MORE: &[&str] = &["view-more-symbolic", "open-menu-symbolic"];

const PIN: &[&str] = &["view-pin-symbolic", "pin-symbolic", "emblem-favorite-symbolic"];
const CLOSE_TAB: &[&str] = &["window-close-symbolic", "process-stop-symbolic"];
const PAGE_ICON: &[&str] = &["text-html-symbolic", "web-browser-symbolic", "applications-internet-symbolic"];
/// a tab's width in the strip (it scrolls when they don't fit)
const TAB_W: i32 = 190;

/// A page's address ("" for none yet)
fn view_uri(v: &WebView) -> String {
    v.uri().map(|s| s.to_string()).unwrap_or_default()
}

/// The settings each tab's page gets (its own: the Google quirk sets the
/// user agent per page)
fn page_settings() -> webkit6::Settings {
    let settings = webkit6::Settings::new();
    settings.set_enable_developer_extras(false);
    settings.set_enable_back_forward_navigation_gestures(true);
    settings.set_javascript_can_open_windows_automatically(false);
    settings.set_media_playback_requires_user_gesture(true);
    settings.set_allow_file_access_from_file_urls(false);
    settings.set_allow_universal_access_from_file_urls(false);
    settings.set_enable_smooth_scrolling(true);
    perms::enable_media(&settings);
    settings
}

/// The window's Wayland app id (Hyprland's class) set again: GTK has no
/// call for it, GDK's Wayland backend has (on an X11 surface, nothing)
fn set_app_id(window: &gtk::Window, id: &str) {
    extern "C" {
        fn gdk_wayland_toplevel_set_application_id(toplevel: *mut std::ffi::c_void, application_id: *const std::ffi::c_char);
    }
    let Some(surface) = window.surface() else { return };
    if surface.type_().name() != "GdkWaylandToplevel" {
        return;
    }
    let Ok(c) = std::ffi::CString::new(id) else { return };
    let ptr = glib::object::ObjectType::as_ptr(&surface) as *mut std::ffi::c_void;
    unsafe { gdk_wayland_toplevel_set_application_id(ptr, c.as_ptr()) }
}

/// GDK's key as the shortcut table has it (src/keys.rs)
fn key_of(k: gdk::Key) -> keys::Key {
    use keys::Key as K;
    match k {
        gdk::Key::Tab | gdk::Key::ISO_Left_Tab | gdk::Key::KP_Tab => K::Tab,
        gdk::Key::Page_Up | gdk::Key::KP_Page_Up => K::PageUp,
        gdk::Key::Page_Down | gdk::Key::KP_Page_Down => K::PageDown,
        gdk::Key::Escape => K::Escape,
        gdk::Key::space => K::Space,
        gdk::Key::Left => K::Left,
        gdk::Key::Right => K::Right,
        gdk::Key::F5 => K::F5,
        gdk::Key::F6 => K::F6,
        _ => match k.to_lower().to_unicode() {
            Some(c) if c.is_ascii_digit() => K::Digit(c as u8 - b'0'),
            Some(c) if c.is_alphabetic() => K::Char(c),
            _ => K::Other,
        },
    }
}

/// One tab: a page of its own (its own user agent for the Google quirk,
/// reading mode, selection, permission questions; the window's one network
/// session) and its button in the strip
struct Tab {
    id: u64,
    view: WebView,
    content: UserContentManager,
    /// Google Search's user agent (src/quirk.rs)
    quirk: Rc<quirk::Quirk>,
    /// the tab started from a file (only then may file:// pages load)
    from_file: Cell<bool>,
    /// reading mode is on
    reader: Cell<bool>,
    /// reading mode once its page is in (--reader)
    reader_at_load: Cell<bool>,
    /// the page's selected text now (SELECTION_JS)
    selection: RefCell<String>,
    button: gtk::Box,
    favicon: gtk::Image,
    name: gtk::Label,
}

struct App {
    args: Args,
    palette: theme::Palette,
    window: gtk::Window,
    root: gtk::Box,
    /// one network session for every tab
    session: NetworkSession,
    /// the tabs' pages, the shown one on top
    pages: gtk::Stack,
    /// the tab strip (shown with two tabs or more), and its row
    strip: gtk::ScrolledWindow,
    strip_row: gtk::Box,
    tabs: RefCell<tabs::Tabs>,
    open_tabs: RefCell<HashMap<u64, Rc<Tab>>>,
    /// the ad blocker's compiled list, once it's ready (every tab gets it)
    filter: RefCell<Option<webkit6::UserContentFilter>>,
    perms: perms::Perms,
    back: gtk::Button,
    forward: gtk::Button,
    reload: gtk::Button,
    glyph: gtk::Image,
    thumb: Option<gtk::Image>,
    stack: gtk::Stack,
    label: gtk::Label,
    entry: gtk::Entry,
    reader: gtk::ToggleButton,
    keep: gtk::ToggleButton,
    keep_action: gio::SimpleAction,
    menu: gio::Menu,
    progress: gtk::ProgressBar,
    sheet: gtk::Box,
    list: gtk::ListBox,
    shown: RefCell<Vec<history::Visit>>,
    history: RefCell<history::History>,
    history_path: PathBuf,
    /// a word in the pill for a moment ("Downloaded …"), over the title
    note: RefCell<Option<String>>,
    /// the reader or keep button changed by this program, not by a press
    quiet: Cell<bool>,
    /// the page is full screen (Esc leaves that first)
    fullscreen: Cell<bool>,
    /// the answer is out (--signin, --portal): nothing more on stdout
    answered: Cell<bool>,
    /// the first page is loading (once the blocker is ready)
    begun: Cell<bool>,
    /// the --from/--at rule is on in Hyprland until the window is placed
    placing: Cell<bool>,
    /// kept open (the pin, Ctrl+K): Esc doesn't close it, it's an app
    /// window (class tessera-web-kept), the shell's links come to it as tabs
    kept: Cell<bool>,
    /// the hand-over socket, while this is the kept window that has it
    owner: RefCell<Option<single::Owner>>,
    /// the kept window's timer is running
    ticking: Cell<bool>,
    /// last time's kept window, never closed: the menu's "Reopen last tabs"
    restore: RefCell<Option<session::Kept>>,
    /// --placeholder: the picture over the page until it first paints
    placeholder: RefCell<Option<gtk::Widget>>,
    main_loop: glib::MainLoop,
}

/// Search's hidden page (render.rs --keep), handed to a window: its view
/// with its content, its user agent quirk and its session
pub struct Adopted {
    pub view: WebView,
    pub content: UserContentManager,
    pub quirk: Rc<quirk::Quirk>,
    pub session: NetworkSession,
}

impl App {
    fn answers(&self) -> bool {
        matches!(self.args.mode, Mode::SignIn { .. } | Mode::Portal)
    }

    /// The address field takes typing (not in sign-in, Quick Look or a
    /// Wi-Fi sign-in page)
    fn editable(&self) -> bool {
        matches!(self.args.mode, Mode::Browse | Mode::Lens(_))
    }

    /// Tabs and keeping open: plain browsing only (--lens, --portal,
    /// --signin, --quicklook are one page each)
    fn tabbed(&self) -> bool {
        self.args.mode == Mode::Browse
    }

    fn lens(&self) -> bool {
        matches!(self.args.mode, Mode::Lens(_))
    }

    fn tab(&self, id: u64) -> Option<Rc<Tab>> {
        self.open_tabs.borrow().get(&id).cloned()
    }

    /// The tab shown
    fn cur(&self) -> Option<Rc<Tab>> {
        let id = self.tabs.borrow().current()?;
        self.tab(id)
    }

    fn is_cur(&self, t: &Tab) -> bool {
        self.tabs.borrow().current() == Some(t.id)
    }

    fn uri(&self) -> String {
        self.cur().map(|t| view_uri(&t.view)).unwrap_or_default()
    }

    fn keeps_history(&self, uri: &str) -> bool {
        match self.args.mode {
            Mode::Browse => true,
            Mode::Lens(_) => !nav::is_google(uri),
            _ => false,
        }
    }

    fn editing(&self) -> bool {
        self.stack.visible_child_name().as_deref() == Some("edit")
    }

    /// The bar as the shown tab's page is now: the pill's words, its glyph
    /// and picture, the buttons that can do something
    fn refresh(&self) {
        let Some(t) = self.cur() else { return };
        let view = &t.view;
        let uri = view_uri(view);
        let title = view.title().map(|s| s.to_string()).unwrap_or_default();
        let text = match self.note.borrow().as_ref() {
            Some(n) => n.clone(),
            None => nav::bar_text(self.lens(), self.args.title.as_deref(), &title, &uri),
        };
        self.label.set_text(&text);
        self.label.set_tooltip_text((!uri.is_empty() && uri != "about:blank").then_some(nav::display(&uri)).as_deref());
        let picture = self.lens() && text == "Search by picture";
        if let Some(th) = &self.thumb {
            th.set_visible(picture);
        }
        self.glyph.set_visible(!picture);
        self.glyph.set_from_gicon(&gio::ThemedIcon::from_names(if nav::scheme_of(&uri) == "https" { SECURE } else { SEARCH }));
        self.back.set_sensitive(view.can_go_back());
        self.forward.set_sensitive(view.can_go_forward());
        let loading = view.is_loading();
        self.reload.set_child(Some(&icon(if loading { STOP } else { RELOAD })));
        self.reload.set_tooltip_text(Some(if loading { "Stop" } else { "Reload" }));
        let page = matches!(nav::scheme_of(&uri).as_str(), "http" | "https" | "file");
        self.reader.set_sensitive(page && !loading || self.reader.is_active());
        let w = if title.trim().is_empty() { "Tessera Web".to_string() } else { title.trim().to_string() };
        self.window.set_title(Some(&w));
    }

    /// A tab's words in the strip: its page's title, else where it is
    fn label_tab(&self, t: &Tab) {
        let title = t.view.title().map(|s| s.trim().to_string()).unwrap_or_default();
        let uri = view_uri(&t.view);
        let text = if !title.is_empty() {
            title
        } else if uri.is_empty() || uri == "about:blank" {
            "New tab".to_string()
        } else {
            nav::display(&uri)
        };
        t.name.set_text(&text);
        t.button.set_tooltip_text(Some(&text));
    }

    /// A word in the pill for a few seconds
    fn say(self: &Rc<Self>, text: &str) {
        *self.note.borrow_mut() = Some(text.to_string());
        self.refresh();
        let app = self.clone();
        let mine = text.to_string();
        glib::timeout_add_local_once(Duration::from_secs(4), move || {
            if app.note.borrow().as_deref() == Some(mine.as_str()) {
                *app.note.borrow_mut() = None;
                app.refresh();
            }
        });
    }

    fn go(&self, uri: &str) {
        self.end_edit(true);
        self.load(uri);
    }

    /// Google let this browser through (its results page loaded, and was
    /// still there a moment later: not a check that sends on to /sorry):
    /// Search's web results stop backing off (google-ok.json, src/quirk.rs)
    fn note_google_ok(self: &Rc<Self>, t: &Rc<Tab>) {
        let uri = view_uri(&t.view);
        if !t.quirk.on() || !quirk::is_results_page(&uri) {
            return;
        }
        let wt = Rc::downgrade(t);
        glib::timeout_add_local_once(Duration::from_secs(3), move || {
            if wt.upgrade().is_some_and(|t| view_uri(&t.view) == uri) {
                let path = data_dir().join(quirk::OK_FILE);
                let tmp = path.with_extension("json.tmp");
                if std::fs::write(&tmp, quirk::ok_json(now())).and_then(|_| std::fs::rename(&tmp, &path)).is_err() {
                    let _ = std::fs::remove_file(&tmp);
                }
            }
        });
    }

    /// Opens an address in a tab (with the user agent it gets: src/quirk.rs)
    fn load_in(&self, t: &Tab, uri: &str) {
        t.quirk.set_for(uri);
        t.view.load_uri(uri);
    }

    /// Opens an address in the shown tab
    fn load(&self, uri: &str) {
        if let Some(t) = self.cur() {
            self.load_in(&t, uri);
        }
    }

    /// The pill becomes the address field, its address selected
    fn edit(&self) {
        if !self.editable() || self.editing() {
            return;
        }
        let uri = self.uri();
        self.entry.set_text(if uri == "about:blank" { "" } else { &uri });
        self.stack.set_visible_child_name("edit");
        self.entry.grab_focus();
        self.entry.select_region(0, -1);
        self.sheet.set_visible(false);
    }

    /// Back to the pill's words; `to_page`: the page takes the keys again
    fn end_edit(&self, to_page: bool) {
        self.sheet.set_visible(false);
        self.shown.borrow_mut().clear();
        if self.editing() {
            self.stack.set_visible_child_name("show");
            if to_page {
                if let Some(t) = self.cur() {
                    t.view.grab_focus();
                }
            }
        }
        self.refresh();
    }

    /// The history's pages for what's typed, under the bar
    fn suggest(&self) {
        let q = self.entry.text().to_string();
        let found = if q.trim().is_empty() || q == self.uri() { Vec::new() } else { self.history.borrow().suggest(&q, 6, now()) };
        while let Some(row) = self.list.row_at_index(0) {
            self.list.remove(&row);
        }
        for v in &found {
            let b = gtk::Box::new(gtk::Orientation::Vertical, 1);
            let t = gtk::Label::new(Some(if v.title.is_empty() { v.url.as_str() } else { v.title.as_str() }));
            t.set_xalign(0.0);
            t.set_ellipsize(pango::EllipsizeMode::End);
            let u = gtk::Label::new(Some(nav::display(&v.url).as_str()));
            u.set_xalign(0.0);
            u.set_ellipsize(pango::EllipsizeMode::Middle);
            u.add_css_class("url");
            b.append(&t);
            b.append(&u);
            let row = gtk::ListBoxRow::new();
            row.set_child(Some(&b));
            row.set_focusable(false);
            self.list.append(&row);
        }
        self.sheet.set_visible(!found.is_empty() && self.editing());
        *self.shown.borrow_mut() = found;
    }

    /// Up and down through the suggestions (the field keeps the keys)
    fn step(&self, by: i32) {
        let n = self.shown.borrow().len() as i32;
        if n == 0 {
            return;
        }
        let cur = self.list.selected_row().map_or(-1, |r| r.index());
        let next = if cur < 0 { if by > 0 { 0 } else { n - 1 } } else { (cur + by).rem_euclid(n) };
        if let Some(row) = self.list.row_at_index(next) {
            self.list.select_row(Some(&row));
        }
    }

    /// Enter in the address field: the suggestion picked, else what's typed
    fn enter(&self) {
        let picked = self.list.selected_row().and_then(|r| self.shown.borrow().get(r.index() as usize).map(|v| v.url.clone()));
        let target = picked.or_else(|| nav::typed(&self.entry.text()));
        match target {
            Some(t) => self.go(&t),
            None => self.end_edit(true),
        }
    }

    /// The answer, once (--signin: where it ended; --portal: online)
    fn finish(&self, uri: &str) {
        if self.answers() && !self.answered.get() {
            self.answered.set(true);
            emit(serde_json::json!({"event": "done", "url": uri}));
        }
        self.close();
    }

    /// The window closes (by you: a kept window's tabs aren't offered again)
    fn close(&self) {
        if self.answers() && !self.answered.get() {
            self.answered.set(true);
            emit(serde_json::json!({"event": "closed"}));
        }
        if self.placing.replace(false) {
            place::eval(place::rule_off_lua());
        }
        if self.kept.get() {
            let path = kept_path();
            let mut k = session::Kept::load(&path);
            self.remember_size(&mut k);
            k.open = false;
            if let Err(e) = k.save(&path) {
                eprintln!("tessera-web: the kept window's size wasn't saved: {e}");
            }
        }
        self.owner.borrow_mut().take();
        self.window.set_visible(false);
        self.main_loop.quit();
    }

    fn save_history(&self) {
        if let Err(e) = self.history.borrow().save(&self.history_path) {
            eprintln!("tessera-web: the history wasn't saved: {e}");
        }
    }

    /// Settings' and the menu's "Clear history and website data": cookies,
    /// storage, the cache and the history
    fn clear_data(self: &Rc<Self>) {
        if let Some(m) = self.session.website_data_manager() {
            m.clear(webkit6::WebsiteDataTypes::all(), glib::TimeSpan(0), None::<&gio::Cancellable>, |r| {
                if let Err(e) = r {
                    eprintln!("tessera-web: website data wasn't cleared: {e}");
                }
            });
        }
        self.history.borrow_mut().clear();
        self.save_history();
        self.say("History and website data cleared");
    }

    /// Reading mode on in a tab (the article alone: src/reader.js, else a
    /// word why not), or off (the page as it was)
    fn set_reader(self: &Rc<Self>, t: &Rc<Tab>, on: bool) {
        t.reader.set(on);
        if self.is_cur(t) {
            self.quiet.set(true);
            self.reader.set_active(on);
            self.quiet.set(false);
        }
        if !on {
            t.view.reload();
            return;
        }
        let cfg = serde_json::json!({ "css": theme::reader_css(&self.palette) });
        let script = format!("var TESSERA_READER = {cfg};\n{READER_JS}");
        let (app, wt) = (self.clone(), Rc::downgrade(t));
        t.view.evaluate_javascript(&script, Some("tessera-reader"), None, None::<&gio::Cancellable>, move |r| {
            let ok = matches!(&r, Ok(v) if v.to_str().as_str() == "ok");
            let Some(t) = wt.upgrade() else { return };
            if !ok {
                t.reader.set(false);
                if app.is_cur(&t) {
                    app.quiet.set(true);
                    app.reader.set_active(false);
                    app.quiet.set(false);
                    app.say("There's no article to read on this page");
                }
            }
        });
    }

    /// A navigation or a response in a tab: --done, the schemes a page may
    /// open, Quick Look's links, a link to a tab of its own, new windows,
    /// downloads
    fn decide(self: &Rc<Self>, t: &Rc<Tab>, decision: &PolicyDecision, kind: PolicyDecisionType) -> bool {
        match kind {
            PolicyDecisionType::NavigationAction | PolicyDecisionType::NewWindowAction => {
                let Some(nav_decision) = decision.downcast_ref::<NavigationPolicyDecision>() else { return false };
                let Some(action) = nav_decision.navigation_action() else { return false };
                let uri = action.request().and_then(|r| r.uri()).map(|s| s.to_string()).unwrap_or_default();
                if let Mode::SignIn { done, .. } = &self.args.mode {
                    if nav::done_matches(&uri, done) {
                        decision.ignore();
                        self.finish(&uri);
                        return true;
                    }
                }
                let scheme = nav::scheme_of(&uri);
                if !matches!(scheme.as_str(), "http" | "https" | "about" | "data" | "blob" | "file" | "") {
                    // (mailto:, tel:, an app's own scheme: the system's handler)
                    decision.ignore();
                    if action.is_user_gesture() {
                        detach("xdg-open", &[&uri]);
                    }
                    return true;
                }
                if scheme == "file" && !t.from_file.get() {
                    // (a web page never opens the computer's files)
                    decision.ignore();
                    return true;
                }
                let clicked = action.navigation_type() == webkit6::NavigationType::LinkClicked;
                if self.args.mode == Mode::QuickLook && clicked && !same_page(&uri, &view_uri(&t.view)) {
                    // (a preview stays one page: a link opens in your browser)
                    decision.ignore();
                    open_in_browser(&uri);
                    return true;
                }
                let behind = action.mouse_button() == 2 || action.modifiers() & gdk::ModifierType::CONTROL_MASK.bits() != 0;
                if self.tabbed() && clicked && behind && nav::is_http(&uri) {
                    // (a middle click or Ctrl+click: a tab of its own, behind this one)
                    decision.ignore();
                    let (a, from) = (self.clone(), t.id);
                    glib::idle_add_local_once(move || {
                        a.open_tab(&uri, Some(from), false, false);
                    });
                    return true;
                }
                if kind == PolicyDecisionType::NewWindowAction {
                    if self.tabbed() {
                        // (target=_blank, window.open: WebKit goes on to
                        // `create`, which makes it a tab)
                        return false;
                    }
                    // (one page: a link meant for a new window opens here)
                    decision.ignore();
                    if !uri.is_empty() {
                        self.load_in(t, &uri);
                    }
                    return true;
                }
                false
            }
            PolicyDecisionType::Response => {
                let Some(r) = decision.downcast_ref::<ResponsePolicyDecision>() else { return false };
                if r.is_main_frame_main_resource() && !r.is_mime_type_supported() {
                    decision.download();
                    return true;
                }
                false
            }
            _ => false,
        }
    }

    /// The first page, once the blocker is ready (or not wanted)
    fn begin(self: &Rc<Self>) {
        if self.begun.replace(true) {
            return;
        }
        let Some(t) = self.cur() else { return };
        match &self.args.mode {
            Mode::Lens(path) => match lens::read(path) {
                Ok(data) => {
                    let ms = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis());
                    let html = lens::page(&data, lens::mime(&data, path), ms, self.palette.dark);
                    t.view.load_html(&html, None);
                }
                Err(why) => t.view.load_html(&message_page(why, &self.palette), None),
            },
            Mode::SignIn { url, .. } => t.view.load_uri(url),
            Mode::Portal => {
                let start = self.args.target.as_deref().and_then(nav::typed).unwrap_or_else(portal_check_uri);
                t.view.load_uri(&start);
                watch_online(self.clone());
            }
            Mode::Browse | Mode::QuickLook => {
                let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("/"));
                match self.args.target.as_deref().and_then(|x| args::start_uri(x, &cwd, |p| p.is_file())) {
                    Some(uri) => {
                        t.from_file.set(uri.starts_with("file://"));
                        if t.from_file.get() && self.args.mode == Mode::QuickLook {
                            // (a downloaded HTML file previewed: no scripts)
                            if let Some(s) = WebViewExt::settings(&t.view) {
                                s.set_enable_javascript(false);
                            }
                        }
                        self.load_in(&t, &uri);
                    }
                    None => {
                        t.view.load_uri("about:blank");
                        self.edit();
                    }
                }
            }
        }
    }

    /// The page has painted: the --placeholder picture goes
    fn drop_placeholder(&self) {
        if let Some(p) = self.placeholder.borrow_mut().take() {
            p.set_visible(false);
        }
    }

    /// The blocker's list is ready: every tab has it, and every tab to come
    fn use_filter(&self, f: webkit6::UserContentFilter) {
        for t in self.open_tabs.borrow().values() {
            t.content.add_filter(&f);
        }
        *self.filter.borrow_mut() = Some(f);
    }

    /// A tab (its page empty yet). `related`: the page whose window.open or
    /// target=_blank link it is (it shares that page's web process, and
    /// window.opener works). `opener`: the tab whose link opened it (it goes
    /// after it); `select`: shown now.
    fn new_tab(self: &Rc<Self>, related: Option<&WebView>, opener: Option<u64>, select: bool) -> Rc<Tab> {
        self.new_tab_with(related, opener, select, None)
    }

    /// `new_tab`, or (`given`) a tab round a page that's there already:
    /// Search's hidden render, shown (`adopt`), its page as it is
    fn new_tab_with(self: &Rc<Self>, related: Option<&WebView>, opener: Option<u64>, select: bool, given: Option<(WebView, UserContentManager, Rc<quirk::Quirk>)>) -> Rc<Tab> {
        let (view, content, quirk) = match given {
            Some((view, content, quirk)) => {
                // (drawn out of sight at the picture's size and zoom, muted:
                // now a tab's, laid out by the window; the page stays)
                if let Some(s) = WebViewExt::settings(&view) {
                    s.set_enable_back_forward_navigation_gestures(true);
                    s.set_enable_smooth_scrolling(true);
                    perms::enable_media(&s);
                }
                view.set_size_request(-1, -1);
                view.set_zoom_level(1.0);
                view.set_is_muted(false);
                (view, content, quirk)
            }
            None => {
                let content = UserContentManager::new();
                if let Some(f) = self.filter.borrow().as_ref() {
                    content.add_filter(f);
                }
                let settings = page_settings();
                let builder = WebView::builder().user_content_manager(&content).settings(&settings);
                let view = match related {
                    Some(r) => builder.related_view(r).build(),
                    None => builder.network_session(&self.session).build(),
                };
                // (Google Search as Safari on a Mac: never for sign-in or Wi-Fi sign-in pages)
                let quirk = quirk::Quirk::new(&view, matches!(self.args.mode, Mode::Browse | Mode::Lens(_) | Mode::QuickLook));
                (view, content, quirk)
            }
        };
        if self.editable() {
            // (the selected text, for the menu's search: in a world of its own;
            // an adopted page has it from its next load on)
            content.register_script_message_handler(SELECTION_HANDLER, Some(SELECTION_WORLD));
            content.add_script(&webkit6::UserScript::for_world(SELECTION_JS, webkit6::UserContentInjectedFrames::AllFrames, webkit6::UserScriptInjectionTime::End, SELECTION_WORLD, &[], &[]));
        }
        view.set_vexpand(true);
        view.set_hexpand(true);
        view.add_css_class("page");
        let pg = self.palette.page;
        // (pages are never see-through: only the bar is glass)
        view.set_background_color(&gdk::RGBA::new(pg[0] as f32 / 255.0, pg[1] as f32 / 255.0, pg[2] as f32 / 255.0, 1.0));

        // Its button in the strip: the site's picture, the title, ✕ on hover
        let favicon = icon(PAGE_ICON);
        favicon.set_pixel_size(16);
        favicon.add_css_class("favicon");
        let name = gtk::Label::new(Some("New tab"));
        name.set_xalign(0.0);
        name.set_hexpand(true);
        name.set_ellipsize(pango::EllipsizeMode::End);
        name.set_max_width_chars(24);
        name.set_width_chars(4);
        let close = icon_button(CLOSE_TAB, "Close tab");
        close.add_css_class("close");
        let button = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        button.add_css_class("tab");
        button.set_size_request(TAB_W, -1);
        button.append(&favicon);
        button.append(&name);
        button.append(&close);

        let id = self.tabs.borrow_mut().open(opener, select);
        let t = Rc::new(Tab {
            id,
            view: view.clone(),
            content,
            quirk,
            from_file: Cell::new(false),
            reader: Cell::new(false),
            reader_at_load: Cell::new(false),
            selection: RefCell::new(String::new()),
            button: button.clone(),
            favicon,
            name,
        });
        self.open_tabs.borrow_mut().insert(id, t.clone());
        self.pages.add_child(&view);
        self.strip_row.append(&button);
        self.perms.watch(&view);
        {
            let a = self.clone();
            close.connect_clicked(move |_| a.close_tab(id));
        }
        wire_tab(self, &t);
        self.order_strip();
        if self.tabs.borrow().current() == Some(id) {
            self.show(id);
        }
        self.strip.set_visible(self.tabs.borrow().len() >= 2);
        t
    }

    /// A tab with this address (a link's, the shell's, last time's)
    fn open_tab(self: &Rc<Self>, uri: &str, opener: Option<u64>, select: bool, reader: bool) -> Rc<Tab> {
        let t = self.new_tab(None, opener, select);
        t.reader_at_load.set(reader);
        t.from_file.set(uri.starts_with("file://"));
        self.load_in(&t, uri);
        self.save_kept();
        t
    }

    /// Ctrl+T: an empty tab at the end, the address field ready
    fn blank_tab(self: &Rc<Self>) {
        let t = self.new_tab(None, None, true);
        t.view.load_uri("about:blank");
        self.edit();
    }

    /// Shows a tab: its page, its reading mode, its question, the bar as it is
    fn show(self: &Rc<Self>, id: u64) {
        let Some(t) = self.tab(id) else { return };
        self.tabs.borrow_mut().select(id);
        if self.editing() {
            self.end_edit(false);
        }
        self.pages.set_visible_child(&t.view);
        for (tid, other) in self.open_tabs.borrow().iter() {
            if *tid == id {
                other.button.add_css_class("current");
            } else {
                other.button.remove_css_class("current");
            }
        }
        self.quiet.set(true);
        self.reader.set_active(t.reader.get());
        self.quiet.set(false);
        self.perms.show(&t.view);
        let loading = t.view.is_loading();
        self.progress.set_opacity(if loading { 1.0 } else { 0.0 });
        self.progress.set_fraction(if loading { t.view.estimated_load_progress() } else { 0.0 });
        self.refresh();
        t.view.grab_focus();
        self.save_kept();
    }

    /// The next tab or the one before (Ctrl+Tab, Ctrl+Shift+Tab)
    fn step_tab(self: &Rc<Self>, by: i32) {
        let id = self.tabs.borrow_mut().step(by);
        if let Some(id) = id {
            self.show(id);
        }
    }

    /// Closes a tab (the last one: the window)
    fn close_tab(self: &Rc<Self>, id: u64) {
        if self.tabs.borrow().len() <= 1 {
            self.close();
            return;
        }
        let Some(t) = self.open_tabs.borrow_mut().remove(&id) else { return };
        let next = self.tabs.borrow_mut().close(id);
        self.perms.forget(&t.view);
        self.pages.remove(&t.view);
        self.strip_row.remove(&t.button);
        if let Some(n) = next {
            self.show(n);
        }
        self.strip.set_visible(self.tabs.borrow().len() >= 2);
        self.save_kept();
    }

    /// The strip's buttons in the tabs' order
    fn order_strip(&self) {
        let order: Vec<u64> = self.tabs.borrow().order().to_vec();
        let map = self.open_tabs.borrow();
        let mut prev: Option<gtk::Widget> = None;
        for id in order {
            if let Some(t) = map.get(&id) {
                self.strip_row.reorder_child_after(&t.button, prev.as_ref());
                prev = Some(t.button.clone().upcast());
            }
        }
    }

    /// The tab whose button is at `x` in the strip's row
    fn tab_at(&self, x: f64) -> Option<u64> {
        let map = self.open_tabs.borrow();
        map.values().find(|t| t.button.compute_bounds(&self.strip_row).is_some_and(|r| x >= r.x() as f64 && x < (r.x() + r.width()) as f64)).map(|t| t.id)
    }

    /// A tab dragged in the strip, its pointer at `x`: it takes the place
    /// among the others that `x` is at
    fn drag_tab(&self, id: u64, x: f64) {
        let order: Vec<u64> = self.tabs.borrow().order().to_vec();
        let mut index = 0;
        for other in order.iter().filter(|o| **o != id) {
            let Some(t) = self.tab(*other) else { continue };
            if t.button.compute_bounds(&self.strip_row).is_some_and(|r| ((r.x() + r.width() / 2.0) as f64) < x) {
                index += 1;
            }
        }
        let moved = self.tabs.borrow_mut().move_to(id, index);
        if moved {
            self.order_strip();
            self.save_kept();
        }
    }

    /// "Open in your browser" done: a quick-look window closes (only that
    /// tab when there are others); a kept one stays
    fn after_browser(self: &Rc<Self>) {
        if self.kept.get() {
            return;
        }
        let (n, cur) = (self.tabs.borrow().len(), self.tabs.borrow().current());
        match cur {
            Some(id) if n > 1 => self.close_tab(id),
            _ => self.close(),
        }
    }

    fn remember_size(&self, k: &mut session::Kept) {
        let (w, h) = (self.window.width(), self.window.height());
        if session::size_ok(w, h) {
            k.size = Some((w, h));
        }
    }

    /// While kept: its tabs and size in kept.json (left open should the
    /// window never get to close: "Reopen last tabs" next time)
    fn save_kept(&self) {
        if !self.kept.get() {
            return;
        }
        let path = kept_path();
        let mut k = session::Kept::load(&path);
        let (order, cur) = {
            let tabs = self.tabs.borrow();
            (tabs.order().to_vec(), tabs.current().and_then(|c| tabs.index_of(c)).unwrap_or(0))
        };
        let urls: Vec<String> = order.iter().filter_map(|id| self.tab(*id)).map(|t| view_uri(&t.view)).collect();
        k.set_tabs(std::process::id(), &urls, cur);
        self.remember_size(&mut k);
        if let Err(e) = k.save(&path) {
            eprintln!("tessera-web: the kept window's tabs weren't saved: {e}");
        }
    }

    /// Keep open (the pin, the menu, Ctrl+K) or back to a quick look
    fn set_kept(self: &Rc<Self>, on: bool) {
        if self.tabbed() && self.kept.get() != on {
            self.kept.set(on);
            let path = kept_path();
            let mut k = session::Kept::load(&path);
            let class = if on { tessera_core::weblink::KEPT_CLASS } else { tessera_core::weblink::CLASS };
            if on {
                if let Some((w, h)) = k.size() {
                    self.window.set_default_size(w, h);
                }
            } else {
                self.remember_size(&mut k);
                k.open = false;
                if let Err(e) = k.save(&path) {
                    eprintln!("tessera-web: the kept window's size wasn't saved: {e}");
                }
                self.owner.borrow_mut().take();
            }
            // The window again under the other class: Hyprland's rules see a
            // new window (kept: an app's, tiled or floating as you like;
            // unkept: the quick-look rule's float, centre and size)
            self.window.set_visible(false);
            glib::set_prgname(Some(class));
            set_app_id(&self.window, class);
            self.window.present();
            // (and on the shown surface, should GDK have kept the old id)
            set_app_id(&self.window, class);
            if on {
                self.claim();
                self.save_kept();
                self.tick();
            }
        }
        let on = self.kept.get();
        self.quiet.set(true);
        self.keep.set_active(on);
        self.quiet.set(false);
        self.keep.set_tooltip_text(Some(if on { "Kept open (Ctrl+K: back to a quick look)" } else { "Keep open (Ctrl+K)" }));
        self.keep_action.set_state(&on.to_variant());
    }

    /// The hand-over socket taken, unless another kept window has it
    fn claim(&self) {
        if self.owner.borrow().is_some() {
            return;
        }
        let Some(p) = single::sock_path() else { return };
        match single::Owner::bind(&p) {
            Ok(o) => *self.owner.borrow_mut() = o,
            Err(e) => eprintln!("tessera-web: links from the shell can't come to this window: {e}"),
        }
    }

    /// While kept: links handed over (a quarter second at most), the socket
    /// taken when it's free, the size remembered
    fn tick(self: &Rc<Self>) {
        if self.ticking.replace(true) {
            return;
        }
        let a = self.clone();
        let n = Cell::new(0u32);
        glib::timeout_add_local(Duration::from_millis(250), move || {
            if !a.kept.get() {
                a.owner.borrow_mut().take();
                a.ticking.set(false);
                return glib::ControlFlow::Break;
            }
            let i = n.get();
            n.set(i.wrapping_add(1));
            let lost = a.owner.borrow().as_ref().is_some_and(|o| !o.still_ours());
            if lost {
                a.owner.borrow_mut().take();
            }
            if a.owner.borrow().is_none() && i % 20 == 19 {
                a.claim();
            }
            let got = a.owner.borrow().as_ref().map(|o| o.poll()).unwrap_or_default();
            for h in got {
                a.handed(h);
            }
            if i % 40 == 39 {
                let path = kept_path();
                let mut k = session::Kept::load(&path);
                let was = k.size;
                a.remember_size(&mut k);
                if k.size != was {
                    let _ = k.save(&path);
                }
            }
            glib::ControlFlow::Continue
        });
    }

    /// A link from the shell, handed over by another tessera-web: a tab of
    /// its own, shown, the window in front
    fn handed(self: &Rc<Self>, h: single::Handover) {
        self.open_tab(&h.url, None, true, h.reader);
        if !h.token.is_empty() {
            self.window.set_startup_id(&h.token);
        }
        self.window.present();
        let lua = place::focus_lua(std::process::id());
        std::thread::spawn(move || {
            place::eval(&lua);
        });
    }

    /// The menu's "Reopen last tabs": last time's kept window again, kept
    fn reopen(self: &Rc<Self>) {
        let Some(k) = self.restore.borrow_mut().take() else { return };
        for i in 0..self.menu.n_items() {
            let action = self.menu.item_attribute_value(i, "action", Some(glib::VariantTy::STRING)).and_then(|v| v.get::<String>());
            if action.as_deref() == Some("web.restore") {
                self.menu.remove(i);
                break;
            }
        }
        // (this window's own empty tab gives way)
        let blank = if self.tabs.borrow().len() == 1 { self.cur().filter(|t| matches!(view_uri(&t.view).as_str(), "" | "about:blank")).map(|t| t.id) } else { None };
        let mut shown = None;
        for (i, u) in k.tabs.iter().enumerate() {
            let t = self.open_tab(u, None, false, false);
            if i == k.current {
                shown = Some(t.id);
            }
        }
        if let Some(id) = shown {
            self.show(id);
        }
        if let Some(id) = blank {
            self.close_tab(id);
        }
        self.set_kept(true);
    }
}

fn kept_path() -> PathBuf {
    data_dir().join(session::FILE)
}

/// The page menu's search item: "Search Google for “water lily”" (the
/// selection cut short)
fn search_label(engine_name: &str, selection: &str) -> String {
    format!("Search {engine_name} for “{}”", tessera_core::weblink::search::short(selection, 28))
}

/// Two addresses that differ only after # are one page
fn same_page(a: &str, b: &str) -> bool {
    let strip = |s: &str| s.split('#').next().unwrap_or("").to_string();
    !a.is_empty() && strip(a) == strip(b)
}

/// A few words on a page of their own, in the look's colours
fn message_page(text: &str, p: &theme::Palette) -> String {
    let k = |c: theme::Rgba| theme::css_color([c[0], c[1], c[2], 255]);
    format!(
        "<!doctype html><html><head><meta charset=\"utf-8\"><style>body {{ margin: 0; height: 100vh; display: grid; place-items: center; font: 15px/1.4 system-ui, sans-serif; background: {}; color: {}; }}</style></head><body><p>{}</p></body></html>",
        k(p.page),
        k(p.text),
        lens::escape(text)
    )
}

/// NetworkManager's connectivity check address (a plain http page a
/// captive portal answers with its sign-in page), from its config
fn portal_check_uri() -> String {
    let mut files = Vec::new();
    for dir in ["/usr/lib/NetworkManager/conf.d", "/run/NetworkManager/conf.d", "/etc/NetworkManager/conf.d"] {
        let mut names: Vec<PathBuf> = std::fs::read_dir(dir).map(|d| d.filter_map(|e| e.ok()).map(|e| e.path()).filter(|p| p.extension().is_some_and(|x| x == "conf")).collect()).unwrap_or_default();
        names.sort();
        if dir == "/etc/NetworkManager/conf.d" {
            if let Ok(t) = std::fs::read_to_string("/etc/NetworkManager/NetworkManager.conf") {
                files.push(t);
            }
        }
        files.extend(names.iter().filter_map(|p| std::fs::read_to_string(p).ok()));
    }
    nav::connectivity_uri(&files).unwrap_or_else(|| "http://ping.archlinux.org/nm-check.txt".into())
}

/// --portal: NetworkManager asked again every few seconds; once it says
/// the computer is fully online, the answer goes out and the window closes
fn watch_online(app: Rc<App>) {
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Arc;
    let online = Arc::new(AtomicBool::new(false));
    let stop = Arc::new(AtomicBool::new(false));
    {
        let (online, stop) = (online.clone(), stop.clone());
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_secs(4));
            while !stop.load(Ordering::Relaxed) {
                let out = std::process::Command::new("nmcli").args(["-t", "networking", "connectivity", "check"]).stdin(std::process::Stdio::null()).stderr(std::process::Stdio::null()).output();
                match out {
                    Ok(o) if String::from_utf8_lossy(&o.stdout).trim() == "full" => {
                        online.store(true, Ordering::Relaxed);
                        return;
                    }
                    Ok(_) => {}
                    Err(_) => return, // (no nmcli: the window stays until closed)
                }
                std::thread::sleep(Duration::from_secs(3));
            }
        });
    }
    glib::timeout_add_local(Duration::from_millis(500), move || {
        if online.load(Ordering::Relaxed) {
            let uri = app.uri();
            app.finish(&uri);
            return glib::ControlFlow::Break;
        }
        if app.answered.get() {
            stop.store(true, Ordering::Relaxed);
            return glib::ControlFlow::Break;
        }
        glib::ControlFlow::Continue
    });
}

/// The blocker's compiled list (compiled now when it isn't yet) given to
/// `got`, then `then`
fn load_blocker(got: impl Fn(webkit6::UserContentFilter) + 'static, then: impl Fn() + Clone + 'static) {
    let dir = cache_dir().join("filters");
    if std::fs::create_dir_all(&dir).is_err() {
        then();
        return;
    }
    let store = webkit6::UserContentFilterStore::new(&dir.to_string_lossy());
    let id = filter_id();
    let (store2, id2, then2) = (store.clone(), id.clone(), then.clone());
    store.load(&id, None::<&gio::Cancellable>, move |r| match r {
        Ok(filter) => {
            got(filter);
            then();
        }
        Err(_) => {
            store2.save(&id2, &glib::Bytes::from_static(BLOCKLIST.as_bytes()), None::<&gio::Cancellable>, move |r| {
                match r {
                    Ok(filter) => got(filter),
                    Err(e) => eprintln!("tessera-web: the ad blocker's list didn't compile: {e}"),
                }
                then2();
            });
        }
    });
}

/// The blocker for one page's content (--render), then `then`
fn with_blocker(content: &UserContentManager, then: impl Fn() + Clone + 'static) {
    let content = content.clone();
    load_blocker(move |f| content.add_filter(&f), then);
}

/// The blocker for every tab, now and to come, then `then`
fn with_blocker_for(app: &Rc<App>, then: impl Fn() + Clone + 'static) {
    let a = app.clone();
    load_blocker(move |f| a.use_filter(f), then);
}

/// The window. `given`: Search's hidden page (`adopt`), its first tab, in
/// its own session
fn build(args: Args, main_loop: glib::MainLoop, given: Option<Adopted>) -> Rc<App> {
    let (given_session, given_tab) = match given {
        Some(g) => (Some(g.session), Some((g.view, g.content, g.quirk))),
        None => (None, None),
    };
    let palette = theme::current();
    if let Some(display) = gdk::Display::default() {
        let css = gtk::CssProvider::new();
        css.load_from_string(&theme::css(&palette));
        gtk::style_context_add_provider_for_display(&display, &css, gtk::STYLE_PROVIDER_PRIORITY_APPLICATION);
    }
    if let Some(s) = gtk::Settings::default() {
        // (GTK's own parts: the menu, the field's selection, in the look's light or dark)
        s.set_property("gtk-application-prefer-dark-theme", palette.dark);
    }

    // The session, one for every tab: site data in the data folder (the portal's never kept)
    let data = data_dir();
    let cache = cache_dir();
    for d in [&data, &cache] {
        let _ = std::fs::create_dir_all(d);
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(d, std::fs::Permissions::from_mode(0o700));
    }
    let session = if let Some(s) = given_session {
        // (Search's render's: for Google, one that keeps nothing)
        s
    } else if args.mode == Mode::Portal {
        NetworkSession::new_ephemeral()
    } else {
        let (site, site_cache) = (data.join("site").to_string_lossy().into_owned(), cache.join("site").to_string_lossy().into_owned());
        NetworkSession::new(Some(site.as_str()), Some(site_cache.as_str()))
    };
    session.set_itp_enabled(true);
    if args.mode == Mode::Browse {
        // (the tabs' pictures, in the site data)
        if let Some(m) = session.website_data_manager() {
            m.set_favicons_enabled(true);
        }
    }

    // The bar: back, forward, reload, the pill, reading mode, keep open, your browser, the menu
    // (laid out with tessera_core::weblink::bar: Circle to Search lands its
    // picture on the thumbnail with the same numbers)
    use tessera_core::weblink::bar as dims;
    let bar = gtk::Box::new(gtk::Orientation::Horizontal, dims::SPACING);
    bar.add_css_class("bar");
    let back = icon_button(BACK, "Back");
    let forward = icon_button(FORWARD, "Forward");
    let reload = icon_button(RELOAD, "Reload");
    let pill = gtk::Box::new(gtk::Orientation::Horizontal, dims::PILL_GAP);
    pill.add_css_class("pill");
    pill.set_hexpand(true);
    pill.set_valign(gtk::Align::Center);
    pill.set_margin_start(dims::PILL_MARGIN);
    pill.set_margin_end(dims::PILL_MARGIN);
    let glyph = icon(SEARCH);
    glyph.add_css_class("glyph");
    let thumb = match &args.mode {
        Mode::Lens(p) => {
            // (a gtk::Image at a fixed pixel size, not a gtk::Picture: a
            // Picture asks for the picture's own width and would be as wide)
            let t = gtk::Image::new();
            if let Some(tex) = thumb_texture(p, dims::THUMB * 3) {
                t.set_paintable(Some(&tex));
            }
            t.set_pixel_size(dims::THUMB);
            t.set_size_request(dims::THUMB, dims::THUMB);
            t.set_valign(gtk::Align::Center);
            t.set_overflow(gtk::Overflow::Hidden);
            t.add_css_class("thumb");
            Some(t)
        }
        _ => None,
    };
    let label = gtk::Label::new(None);
    label.set_xalign(0.0);
    label.set_hexpand(true);
    label.set_ellipsize(pango::EllipsizeMode::End);
    label.add_css_class("where");
    let entry = gtk::Entry::new();
    entry.set_hexpand(true);
    entry.set_placeholder_text(Some("Search or enter address"));
    entry.set_input_purpose(gtk::InputPurpose::Url);
    let stack = gtk::Stack::new();
    stack.set_hexpand(true);
    stack.add_named(&label, Some("show"));
    stack.add_named(&entry, Some("edit"));
    stack.set_visible_child_name("show");
    pill.append(&glyph);
    if let Some(t) = &thumb {
        pill.append(t);
    }
    pill.append(&stack);
    let reader = gtk::ToggleButton::new();
    reader.set_child(Some(&icon(READER)));
    reader.set_tooltip_text(Some("Reading mode"));
    reader.set_focus_on_click(false);
    reader.set_valign(gtk::Align::Center);
    let keep = gtk::ToggleButton::new();
    keep.set_child(Some(&icon(PIN)));
    keep.set_tooltip_text(Some("Keep open (Ctrl+K)"));
    keep.set_focus_on_click(false);
    keep.set_valign(gtk::Align::Center);
    let browser = icon_button(BROWSER, "Open in your browser");
    let tabbed = args.mode == Mode::Browse;
    let menu = gio::Menu::new();
    if tabbed {
        menu.append(Some("New tab"), Some("web.new-tab"));
        menu.append(Some("Keep open"), Some("web.keep"));
    }
    menu.append(Some("Copy link"), Some("web.copy"));
    menu.append(Some("Send to phone"), Some("web.phone"));
    menu.append(Some("Open in your browser"), Some("web.browser"));
    // (last time's kept window, never closed: the shell or the computer restarted)
    let restore = if tabbed { Some(session::Kept::load(&data.join(session::FILE))).filter(|k| k.offers(session::alive)) } else { None };
    if restore.is_some() {
        menu.append(Some("Reopen last tabs"), Some("web.restore"));
    }
    menu.append(Some("Clear history and website data"), Some("web.clear"));
    let more = gtk::MenuButton::new();
    more.set_child(Some(&icon(MORE)));
    more.set_tooltip_text(Some("More"));
    more.set_menu_model(Some(&menu));
    more.set_valign(gtk::Align::Center);
    more.set_focus_on_click(false);
    for w in [back.upcast_ref::<gtk::Widget>(), forward.upcast_ref(), reload.upcast_ref(), pill.upcast_ref(), reader.upcast_ref()] {
        bar.append(w);
    }
    if tabbed {
        bar.append(&keep);
    }
    bar.append(&browser);
    bar.append(&more);
    let progress = gtk::ProgressBar::new();
    progress.add_css_class("progress");
    progress.set_opacity(0.0);

    // The tab strip under the bar (two tabs or more), scrolling sideways
    // when they don't fit
    let strip_row = gtk::Box::new(gtk::Orientation::Horizontal, 4);
    let strip = gtk::ScrolledWindow::new();
    strip.set_policy(gtk::PolicyType::Automatic, gtk::PolicyType::Never);
    strip.set_child(Some(&strip_row));
    strip.add_css_class("tabs");
    strip.set_visible(false);
    let pages = gtk::Stack::new();
    pages.set_vexpand(true);
    pages.set_hexpand(true);
    // (--placeholder: Search's picture of the page over it until it paints,
    // on the page's colour: never a blank window first)
    let page_area = gtk::Overlay::new();
    page_area.set_child(Some(&pages));
    let placeholder = args.placeholder.as_ref().map(|p| {
        let pic = gtk::Picture::for_filename(p);
        pic.set_can_shrink(true);
        pic.set_content_fit(gtk::ContentFit::ScaleDown);
        pic.set_halign(gtk::Align::Start);
        pic.set_valign(gtk::Align::Start);
        let holder = gtk::Box::new(gtk::Orientation::Vertical, 0);
        holder.add_css_class("placeholder");
        holder.set_can_target(false);
        holder.append(&pic);
        page_area.add_overlay(&holder);
        if let Some(display) = gdk::Display::default() {
            let pg = palette.page;
            let css = gtk::CssProvider::new();
            css.load_from_string(&format!(".placeholder {{ background-color: {}; }}", theme::css_color([pg[0], pg[1], pg[2], 255])));
            gtk::style_context_add_provider_for_display(&display, &css, gtk::STYLE_PROVIDER_PRIORITY_APPLICATION);
        }
        holder.upcast::<gtk::Widget>()
    });

    let column = gtk::Box::new(gtk::Orientation::Vertical, 0);
    column.append(&bar);
    column.append(&strip);
    column.append(&progress);
    column.append(&page_area);
    // The suggestions, a sheet over the page under the pill
    let list = gtk::ListBox::new();
    list.set_selection_mode(gtk::SelectionMode::Single);
    list.set_activate_on_single_click(true);
    list.set_focusable(false);
    let sheet = gtk::Box::new(gtk::Orientation::Vertical, 0);
    sheet.add_css_class("suggest");
    sheet.append(&list);
    sheet.set_valign(gtk::Align::Start);
    sheet.set_halign(gtk::Align::Fill);
    sheet.set_margin_top(48);
    sheet.set_margin_start(104);
    sheet.set_margin_end(118);
    sheet.set_visible(false);
    let overlay = gtk::Overlay::new();
    overlay.set_child(Some(&column));
    overlay.add_overlay(&sheet);
    let root = gtk::Box::new(gtk::Orientation::Vertical, 0);
    root.add_css_class("root");
    root.append(&overlay);
    if matches!(args.place, Place::From(_)) {
        root.add_css_class("entering");
    }

    let (w, h) = match args.place {
        Place::From(r) | Place::At(r) => (r.w, r.h),
        Place::Rules => (1180, 780),
    };
    let window = gtk::Window::builder().title(args.title.clone().unwrap_or_else(|| "Tessera Web".into())).default_width(w).default_height(h).decorated(false).build();
    window.add_css_class("tessera-web");
    window.set_child(Some(&root));
    // (site permissions: the camera, the microphone, the screen, notifications; every tab's)
    let perms = perms::attach(&overlay, &window, &menu, &palette, &data);

    let history_path = data.join("history.json");
    let history = if matches!(args.mode, Mode::Browse | Mode::Lens(_)) { history::History::load(&history_path) } else { history::History::default() };
    let keep_action = gio::SimpleAction::new_stateful("keep", None, &false.to_variant());
    let reader_first = args.reader;
    let app = Rc::new(App {
        args,
        palette,
        window,
        root,
        session,
        pages,
        strip,
        strip_row,
        tabs: RefCell::new(tabs::Tabs::default()),
        open_tabs: RefCell::new(HashMap::new()),
        filter: RefCell::new(None),
        perms,
        back,
        forward,
        reload,
        glyph,
        thumb,
        stack,
        label,
        entry,
        reader,
        keep,
        keep_action,
        menu,
        progress,
        sheet,
        list,
        shown: RefCell::new(Vec::new()),
        history: RefCell::new(history),
        history_path,
        note: RefCell::new(None),
        quiet: Cell::new(false),
        fullscreen: Cell::new(false),
        answered: Cell::new(false),
        begun: Cell::new(false),
        placing: Cell::new(false),
        kept: Cell::new(false),
        owner: RefCell::new(None),
        ticking: Cell::new(false),
        restore: RefCell::new(restore),
        placeholder: RefCell::new(placeholder),
        main_loop,
    });
    // (the first tab: the page the command line asked for, once begun; or
    // Search's page, there already)
    let first = app.new_tab_with(None, None, true, given_tab);
    first.reader_at_load.set(reader_first);
    wire(&app, &pill, &browser);
    app.refresh();
    app
}

/// A tab's page's signals
fn wire_tab(app: &Rc<App>, tab: &Rc<Tab>) {
    let v = &tab.view;
    let wt: Weak<Tab> = Rc::downgrade(tab);
    {
        let (a, wt) = (app.clone(), wt.clone());
        v.connect_uri_notify(move |view| {
            let uri = view_uri(view);
            if let Mode::SignIn { done, .. } = &a.args.mode {
                if nav::done_matches(&uri, done) {
                    view.stop_loading();
                    a.finish(&uri);
                    return;
                }
            }
            if let Some(t) = wt.upgrade() {
                a.label_tab(&t);
            }
            a.refresh();
        });
    }
    {
        let (a, wt) = (app.clone(), wt.clone());
        v.connect_title_notify(move |view| {
            let (uri, title) = (view_uri(view), view.title().map(|s| s.to_string()).unwrap_or_default());
            if a.keeps_history(&uri) && a.history.borrow_mut().titled(&uri, &title) {
                a.save_history();
            }
            if let Some(t) = wt.upgrade() {
                a.label_tab(&t);
            }
            a.refresh();
        });
    }
    {
        let wt = wt.clone();
        v.connect_favicon_notify(move |view| {
            let Some(t) = wt.upgrade() else { return };
            match view.favicon() {
                Some(tex) => t.favicon.set_paintable(Some(&tex)),
                None => t.favicon.set_from_gicon(&gio::ThemedIcon::from_names(PAGE_ICON)),
            }
        });
    }
    {
        let (a, wt) = (app.clone(), wt.clone());
        v.connect_load_changed(move |view, ev| {
            let Some(t) = wt.upgrade() else { return };
            let here = a.is_cur(&t);
            match ev {
                webkit6::LoadEvent::Started => {
                    if t.reader.replace(false) && here {
                        a.quiet.set(true);
                        a.reader.set_active(false);
                        a.quiet.set(false);
                    }
                    if here {
                        a.progress.set_opacity(1.0);
                    }
                }
                webkit6::LoadEvent::Committed => {
                    // (--placeholder: a moment for the new page to paint, then it goes)
                    if a.placeholder.borrow().is_some() {
                        let a2 = a.clone();
                        glib::timeout_add_local_once(Duration::from_millis(600), move || a2.drop_placeholder());
                    }
                    let uri = view_uri(view);
                    if a.keeps_history(&uri) {
                        let title = view.title().map(|s| s.to_string()).unwrap_or_default();
                        a.history.borrow_mut().record(&uri, &title, now());
                        a.save_history();
                    }
                    a.save_kept();
                }
                webkit6::LoadEvent::Finished => {
                    a.drop_placeholder();
                    if here {
                        a.progress.set_opacity(0.0);
                        a.progress.set_fraction(0.0);
                    }
                    a.note_google_ok(&t);
                    // (--reader: reading mode once the first page is in)
                    if t.reader_at_load.replace(false) && !t.reader.get() {
                        a.set_reader(&t, true);
                    }
                }
                _ => {}
            }
            a.refresh();
        });
    }
    {
        let (a, wt) = (app.clone(), wt.clone());
        v.connect_estimated_load_progress_notify(move |view| {
            if wt.upgrade().is_some_and(|t| a.is_cur(&t)) {
                a.progress.set_fraction(view.estimated_load_progress());
            }
        });
    }
    {
        let (a, wt) = (app.clone(), wt.clone());
        v.connect_decide_policy(move |_, decision, kind| match wt.upgrade() {
            Some(t) => a.decide(&t, decision, kind),
            None => false,
        });
        // (after it: the user agent follows only what goes ahead)
        tab.quirk.watch(v);
    }
    {
        // (target=_blank and window.open(): a tab, shown, after this one,
        // sharing this page's process so window.opener works; one page
        // only: it opens here)
        let (a, wt) = (app.clone(), wt.clone());
        v.connect_create(move |view, action| {
            let uri = action.request().and_then(|r| r.uri()).map(|s| s.to_string()).unwrap_or_default();
            if uri.starts_with("javascript:") {
                return None;
            }
            if a.tabbed() {
                let opener = wt.upgrade().map(|t| t.id);
                let t = a.new_tab(Some(view), opener, true);
                if !uri.is_empty() {
                    t.quirk.set_for(&uri);
                }
                a.save_kept();
                return Some(t.view.clone().upcast());
            }
            if !uri.is_empty() {
                if let Some(t) = wt.upgrade() {
                    a.load_in(&t, &uri);
                }
            }
            None
        });
    }
    {
        // (window.close() from a page a script opened: its tab closes)
        let (a, wt) = (app.clone(), wt.clone());
        v.connect_close(move |_| {
            let Some(id) = wt.upgrade().map(|t| t.id) else { return };
            let a = a.clone();
            glib::idle_add_local_once(move || a.close_tab(id));
        });
    }
    {
        // The selected text, and the page's menu: "Search Google for “…”"
        // (the engine Settings chose) for a selection, here
        let wt2 = wt.clone();
        tab.content.connect_script_message_received(Some(SELECTION_HANDLER), move |_, value| {
            if let Some(t) = wt2.upgrade() {
                *t.selection.borrow_mut() = value.to_str().to_string();
            }
        });
        let (a, wt) = (app.clone(), wt.clone());
        v.connect_context_menu(move |_, menu, hit| {
            let Some(t) = wt.upgrade() else { return false };
            let selection = t.selection.borrow().clone();
            let words = tessera_core::weblink::search::words(&selection, 400);
            if !a.editable() || !hit.context_is_selection() || words.is_empty() {
                return false;
            }
            let engine = nav::engine();
            let label = search_label(tessera_core::weblink::search::name(engine), &selection);
            let action = gio::SimpleAction::new("search-selection", None);
            let a2 = a.clone();
            let url = tessera_core::weblink::search::url_for(engine, &words);
            action.connect_activate(move |_, _| a2.go(&url));
            menu.append(&webkit6::ContextMenuItem::new_separator());
            menu.append(&webkit6::ContextMenuItem::from_gaction(&action, &label, None));
            false
        });
    }
    {
        let a = app.clone();
        v.connect_enter_fullscreen(move |_| {
            a.fullscreen.set(true);
            false
        });
        let a = app.clone();
        v.connect_leave_fullscreen(move |_| {
            a.fullscreen.set(false);
            false
        });
    }
    {
        let a = app.clone();
        v.connect_web_process_terminated(move |view, _| {
            let uri = view_uri(view);
            view.load_alternate_html(&message_page("This page stopped working. Reload to try again.", &a.palette), &uri, None);
        });
    }
}

/// The window's signals: downloads, the bar's, the strip's, the menu's, the keys
fn wire(app: &Rc<App>, pill: &gtk::Box, browser: &gtk::Button) {
    {
        let a = app.clone();
        app.session.connect_download_started(move |_, download| {
            let a2 = a.clone();
            download.connect_decide_destination(move |d, name| {
                let path = download_path(name);
                d.set_destination(&path.to_string_lossy());
                let shown = path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
                let a3 = a2.clone();
                d.connect_finished(move |_| a3.say(&format!("Downloaded {shown}")));
                true
            });
            let a2 = a.clone();
            download.connect_failed(move |_, e| {
                eprintln!("tessera-web: a download failed: {e}");
                a2.say("The download didn't finish");
            });
        });
    }

    // The bar (on the shown tab)
    {
        let a = app.clone();
        app.back.connect_clicked(move |_| {
            if let Some(t) = a.cur() {
                t.view.go_back();
            }
        });
        let a = app.clone();
        app.forward.connect_clicked(move |_| {
            if let Some(t) = a.cur() {
                t.view.go_forward();
            }
        });
        let a = app.clone();
        app.reload.connect_clicked(move |_| {
            let Some(t) = a.cur() else { return };
            if t.view.is_loading() {
                t.view.stop_loading();
            } else {
                t.view.reload();
            }
        });
        let a = app.clone();
        browser.connect_clicked(move |_| {
            let uri = a.uri();
            if !uri.is_empty() && uri != "about:blank" {
                open_in_browser(&uri);
                a.after_browser();
            }
        });
        let a = app.clone();
        app.reader.connect_toggled(move |b| {
            if a.quiet.get() {
                return;
            }
            if let Some(t) = a.cur() {
                a.set_reader(&t, b.is_active());
            }
        });
        let a = app.clone();
        app.keep.connect_toggled(move |b| {
            if !a.quiet.get() {
                a.set_kept(b.is_active());
            }
        });
        let click = gtk::GestureClick::new();
        let a = app.clone();
        click.connect_released(move |_, _, _, _| a.edit());
        pill.add_controller(click);
        let a = app.clone();
        app.entry.connect_changed(move |_| {
            if a.editing() {
                a.suggest();
            }
        });
        let a = app.clone();
        app.entry.connect_activate(move |_| a.enter());
        let a = app.clone();
        app.list.connect_row_activated(move |_, row| {
            let url = a.shown.borrow().get(row.index() as usize).map(|v| v.url.clone());
            if let Some(u) = url {
                a.go(&u);
            }
        });
        // (leaving the field ends editing: a moment later, so a click on a
        // suggestion lands first)
        let focus = gtk::EventControllerFocus::new();
        let a = app.clone();
        focus.connect_leave(move |_| {
            let a = a.clone();
            glib::timeout_add_local_once(Duration::from_millis(180), move || {
                let inside = gtk::prelude::GtkWindowExt::focus(&a.window).is_some_and(|w| w == *a.entry.upcast_ref::<gtk::Widget>() || w.is_ancestor(&a.entry));
                if a.editing() && !inside {
                    a.end_edit(false);
                }
            });
        });
        app.entry.add_controller(focus);
    }

    // The strip: a press shows a tab, a drag moves it, a middle click closes it
    {
        let dragging: Rc<Cell<Option<(u64, f64)>>> = Rc::new(Cell::new(None));
        let drag = gtk::GestureDrag::new();
        let (a, d) = (app.clone(), dragging.clone());
        drag.connect_drag_begin(move |_, x, _| {
            let id = a.tab_at(x);
            d.set(id.map(|id| (id, x)));
            if let Some(id) = id {
                a.show(id);
            }
        });
        let (a, d) = (app.clone(), dragging.clone());
        drag.connect_drag_update(move |_, dx, _| {
            if let Some((id, x)) = d.get() {
                if dx.abs() >= 8.0 {
                    a.drag_tab(id, x + dx);
                }
            }
        });
        let d = dragging;
        drag.connect_drag_end(move |_, _, _| d.set(None));
        app.strip_row.add_controller(drag);
        let middle = gtk::GestureClick::new();
        middle.set_button(2);
        let a = app.clone();
        middle.connect_pressed(move |_, _, x, _| {
            if let Some(id) = a.tab_at(x) {
                a.close_tab(id);
            }
        });
        app.strip_row.add_controller(middle);
    }

    // The menu's actions
    {
        let group = gio::SimpleActionGroup::new();
        let copy = gio::SimpleAction::new("copy", None);
        let a = app.clone();
        copy.connect_activate(move |_, _| {
            let uri = a.uri();
            if let Some(d) = gdk::Display::default() {
                d.clipboard().set_text(&uri);
                a.say("Link copied");
            }
        });
        let open = gio::SimpleAction::new("browser", None);
        let a = app.clone();
        open.connect_activate(move |_, _| {
            let uri = a.uri();
            if !uri.is_empty() && uri != "about:blank" {
                open_in_browser(&uri);
                a.after_browser();
            }
        });
        // Send to phone: the page's link to the phone last used with Quick
        // Share (the shell's host-sharing, continuity.rs; with none yet, its
        // share sheet opens with the link: the phones nearby, a QR code)
        let phone = gio::SimpleAction::new("phone", None);
        let a = app.clone();
        phone.connect_activate(move |_, _| {
            let uri = a.uri();
            if tessera_core::weblink::is_web(&uri) {
                tessera_core::services::bridge::call(&["sharing", "toPhone", &uri]);
                a.say("Sending to your phone");
            }
        });
        let clear = gio::SimpleAction::new("clear", None);
        let a = app.clone();
        clear.connect_activate(move |_, _| a.clear_data());
        let new_tab = gio::SimpleAction::new("new-tab", None);
        let a = app.clone();
        new_tab.connect_activate(move |_, _| a.blank_tab());
        let a = app.clone();
        app.keep_action.connect_activate(move |_, _| a.set_kept(!a.kept.get()));
        let restore = gio::SimpleAction::new("restore", None);
        let a = app.clone();
        restore.connect_activate(move |_, _| a.reopen());
        group.add_action(&copy);
        group.add_action(&phone);
        group.add_action(&open);
        group.add_action(&clear);
        group.add_action(&new_tab);
        group.add_action(&app.keep_action);
        group.add_action(&restore);
        app.window.insert_action_group("web", Some(&group));
    }

    // Keys, before the page or the field gets them (src/keys.rs)
    {
        let keys = gtk::EventControllerKey::new();
        keys.set_propagation_phase(gtk::PropagationPhase::Capture);
        let a = app.clone();
        keys.connect_key_pressed(move |_, key, _, mods| {
            let ctrl = mods.contains(gdk::ModifierType::CONTROL_MASK);
            let alt = mods.contains(gdk::ModifierType::ALT_MASK);
            let shift = mods.contains(gdk::ModifierType::SHIFT_MASK);
            let stop = glib::Propagation::Stop;
            if a.editing() {
                match key {
                    gdk::Key::Escape => {
                        a.end_edit(true);
                        return stop;
                    }
                    gdk::Key::Down => {
                        a.step(1);
                        return stop;
                    }
                    gdk::Key::Up => {
                        a.step(-1);
                        return stop;
                    }
                    gdk::Key::Return | gdk::Key::KP_Enter if a.list.selected_row().is_some() => {
                        a.enter();
                        return stop;
                    }
                    _ => {}
                }
            }
            let ctx = keys::Ctx {
                editing: a.editing(),
                fullscreen: a.fullscreen.get(),
                editable: a.editable(),
                quicklook: a.args.mode == Mode::QuickLook,
                tabs: a.tabbed(),
                can_keep: a.tabbed(),
                kept: a.kept.get(),
            };
            let Some(act) = keys::action(key_of(key), keys::Mods { ctrl, shift, alt }, ctx) else { return glib::Propagation::Proceed };
            let cur = a.cur();
            match act {
                keys::Action::Close => a.close(),
                keys::Action::Edit => a.edit(),
                keys::Action::CloseTab => {
                    if let Some(t) = cur {
                        a.close_tab(t.id);
                    }
                }
                keys::Action::NewTab => a.blank_tab(),
                keys::Action::NextTab => a.step_tab(1),
                keys::Action::PrevTab => a.step_tab(-1),
                keys::Action::Tab(n) => {
                    let id = a.tabs.borrow_mut().number(n);
                    if let Some(id) = id {
                        a.show(id);
                    }
                }
                keys::Action::Back => {
                    if let Some(t) = cur {
                        t.view.go_back();
                    }
                }
                keys::Action::Forward => {
                    if let Some(t) = cur {
                        t.view.go_forward();
                    }
                }
                keys::Action::Reload => {
                    if let Some(t) = cur {
                        t.view.reload();
                    }
                }
                keys::Action::ToggleKeep => a.set_kept(!a.kept.get()),
            }
            stop
        });
        app.window.add_controller(keys);
    }
    {
        let a = app.clone();
        app.window.connect_close_request(move |_| {
            a.close();
            glib::Propagation::Proceed
        });
    }
}


/// --from/--at through Hyprland: the rule before the window opens
/// (true: one is on), the move once it's shown
fn place_before(args: &Args) -> Option<Rect> {
    let r = match args.place {
        Place::Rules => return None,
        Place::From(r) | Place::At(r) => r,
    };
    if !place::in_hyprland() {
        return None;
    }
    let mons = place::monitors();
    let m = place::monitor_for(&r, &mons)?;
    let still = matches!(args.place, Place::At(_));
    if !place::eval(&place::rule_lua(&r, &m, still)) {
        return None;
    }
    Some(if still { r } else { place::usual(&m) })
}

/// Once the window is on screen: the --from/--at move (Hyprland grows it to
/// its place), the entering look off; `tell`: {"event":"shown"} on stdout
/// (Search fades out as it appears)
fn when_mapped(app: &Rc<App>, target: Option<Rect>, tell: bool) {
    let a = app.clone();
    let told = Cell::new(false);
    app.window.connect_map(move |_| {
        if tell && !told.replace(true) {
            emit(serde_json::json!({"event": "shown"}));
        }
        let a = a.clone();
        glib::timeout_add_local_once(Duration::from_millis(40), move || {
            if let Some(to) = target {
                if a.placing.replace(false) {
                    let lua = format!("{}{}", place::move_lua(std::process::id(), &to), place::rule_off_lua());
                    std::thread::spawn(move || {
                        place::eval(&lua);
                    });
                }
            }
            a.root.remove_css_class("entering");
        });
    });
}

/// Search's Expand (render.rs --keep's "show"): the page its hidden render
/// has, loaded, in this program's browser window (the bar, tabs, keep open,
/// all as any), growing from Search's panel at `from` (layout px). `url`: a
/// result picked, opened from the results page (Back comes back to it).
/// Nothing loads again. Why its own window, even with a kept one open:
/// a tab there would load the page again in that window's session (the
/// seen reload this is for); a result picked does go to a kept window
/// (render.rs), as it loads anyway.
fn adopt(given: Adopted, from: Rect, url: Option<String>, main_loop: glib::MainLoop) -> Rc<App> {
    // (render's windows have a class of their own that Hyprland hides; this
    // one is the browser's)
    glib::set_prgname(Some(tessera_core::weblink::CLASS));
    let args = Args { mode: Mode::Browse, place: Place::From(from), title: None, target: None, reader: false, placeholder: None };
    let target = place_before(&args);
    let app = build(args, main_loop, Some(given));
    app.placing.set(target.is_some());
    when_mapped(&app, target, true);
    // (its page is in: nothing to begin; the blocker for tabs to come)
    app.begun.set(true);
    with_blocker_for(&app, || {});
    if let Some(t) = app.cur() {
        app.label_tab(&t);
        if let Some(u) = url {
            app.load_in(&t, &u);
        }
    }
    app.window.present();
    set_app_id(&app.window, tessera_core::weblink::CLASS);
    if let Some(t) = app.cur() {
        t.view.grab_focus();
    }
    app.refresh();
    app
}

fn main() {
    let argv: Vec<String> = std::env::args().skip(1).collect();
    let args = match args::parse(&argv) {
        Ok(Parsed::Run(a)) => a,
        Ok(Parsed::Help) => {
            println!("{}", args::USAGE);
            return;
        }
        Ok(Parsed::Version) => {
            println!("{}", version());
            return;
        }
        Ok(Parsed::Render(r)) => {
            // (its own class, should a window of it ever be mapped: the
            // Hyprland rule hides it and the shell's lists leave it out)
            glib::set_prgname(Some(tessera_core::weblink::RENDER_CLASS));
            glib::set_application_name("Tessera Web");
            if let Err(e) = gtk::init() {
                emit(serde_json::json!({"event": "error", "message": format!("can't start: {e}"), "url": r.url}));
                std::process::exit(1);
            }
            std::process::exit(render::run(r));
        }
        Err(e) => {
            eprintln!("tessera-web: {e}\n\n{}", args::USAGE);
            std::process::exit(2);
        }
    };
    // A plain link while a window is kept open: a tab there, and this
    // process is done (src/single.rs)
    if let (Some(h), Some(sock)) = (single::hands_over(&args, &std::env::var("XDG_ACTIVATION_TOKEN").unwrap_or_default()), single::sock_path()) {
        if single::send(&sock, &h).is_ok() {
            std::process::exit(0);
        }
    }
    // (the Wayland app id, and so Hyprland's class: tessera-web; kept:
    // tessera-web-kept)
    glib::set_prgname(Some("tessera-web"));
    glib::set_application_name("Tessera Web");
    if let Err(e) = gtk::init() {
        eprintln!("tessera-web: can't start: {e}");
        std::process::exit(1);
    }
    let main_loop = glib::MainLoop::new(None, false);
    let target = place_before(&args);
    let app = build(args, main_loop.clone(), None);
    app.placing.set(target.is_some());
    when_mapped(&app, target, false);
    if app.placeholder.borrow().is_some() {
        // (a page that never paints doesn't keep the picture up)
        let a = app.clone();
        glib::timeout_add_local_once(Duration::from_secs(10), move || a.drop_placeholder());
    }
    // The blocker first (not for sign-in or Wi-Fi pages: nothing may break those)
    let blocked = matches!(app.args.mode, Mode::Browse | Mode::Lens(_) | Mode::QuickLook);
    if blocked {
        // (and once, Google's cookies from before the user agent quirk: src/quirk.rs)
        let a = app.clone();
        quirk::reset_once(&app.session, &data_dir(), move || {
            let a2 = a.clone();
            with_blocker_for(&a, move || a2.begin());
            // (a store that never answers doesn't keep the page waiting)
            glib::timeout_add_local_once(Duration::from_millis(1500), move || a.begin());
        });
    } else {
        app.begin();
    }
    app.window.present();
    if !app.editing() {
        if let Some(t) = app.cur() {
            t.view.grab_focus();
        }
    }
    main_loop.run();
    app.save_history();
    std::process::exit(0);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_blocklist_is_webkits_format() {
        let v: serde_json::Value = serde_json::from_str(BLOCKLIST).expect("blocklist.json is JSON");
        let rules = v.as_array().unwrap();
        assert!(rules.len() > 20);
        for r in rules {
            assert!(r["trigger"]["url-filter"].as_str().is_some_and(|f| !f.is_empty()), "{r}");
            let t = r["action"]["type"].as_str().unwrap();
            assert!(["block", "css-display-none"].contains(&t), "{r}");
            // (WebKit's filters have no alternation or counted repeats)
            let f = r["trigger"]["url-filter"].as_str().unwrap();
            assert!(!f.contains('|') && !f.contains('{'), "{f}");
        }
        // (Google's own pages stay: Lens and sign-in need them)
        assert!(!BLOCKLIST.contains("accounts\\\\.google") && !BLOCKLIST.contains("lens\\\\.google"));
        assert!(filter_id().starts_with("tessera-blocklist-") && filter_id().len() == "tessera-blocklist-".len() + 16);
    }

    #[test]
    fn downloads_never_overwrite() {
        let p = download_path("../../etc/passwd");
        assert!(!p.to_string_lossy().contains("/../"));
        assert!(p.file_name().unwrap().to_string_lossy().contains("passwd"));
        assert_eq!(download_path("").file_name().unwrap(), "download");
    }

    #[test]
    fn the_menus_search_item() {
        assert_eq!(search_label("Google", "  water\n lily "), "Search Google for “water lily”");
        assert_eq!(search_label("DuckDuckGo", "a very long piece of selected text indeed"), "Search DuckDuckGo for “a very long piece of selecte…”");
    }

    #[test]
    fn one_page_by_its_fragment() {
        assert!(same_page("https://a.b/x#y", "https://a.b/x"));
        assert!(!same_page("https://a.b/y", "https://a.b/x"));
        assert!(!same_page("", ""));
        assert!(version().starts_with("tessera-web "));
        assert!(message_page("<b>", &theme::current()).contains("&lt;b&gt;"));
    }
}
