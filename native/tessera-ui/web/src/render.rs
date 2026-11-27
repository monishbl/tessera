//! `tessera-web --render URL --out DIR …`: a page drawn out of sight, for a
//! picture of it that the shell draws natively (Search's live web results,
//! a desktop web clip) and clicks mapped through its links.
//!
//! Never on screen: the page is a WebKitWebView in a GTK window that is
//! never shown (never presented, mapped or even realized, so there is no
//! Wayland surface at all: nothing for the compositor to place, nothing in
//! Alt-Tab, the dock or the Overview, no flash). Nothing lays an unshown
//! window out, so the view is allocated its size here by hand; WebKit lays
//! the page out at that size in its web process, and
//! webkit_web_view_get_snapshot has the web process paint it into a
//! picture (it paints the page itself, flattened, not what a compositor
//! shows, so it needs no window on screen). In this program's own WebKit
//! session (its cookies and consent, as the quick-look browser's) with the
//! ad blocker.
//!
//! Each render writes DIR/shot.png (the area asked for, in the picture's
//! pixels) and DIR/links.json: [{x, y, w, h, href, title}] for the links in
//! the picture (its pixels); a Google results page's results also carry
//! `result: true`, `url` and `snippet`; and DIR/text.txt, the page's words (its
//! article or main part: the assistant reads pages). All are written whole (a new file
//! moved over the old), then one line goes out on stdout:
//! {"event":"rendered","png":…,"links":…,"text":…,"width":…,"height":…,"scale":…,"url":…}
//! With --every it stays and loads the page again every SECONDS; without,
//! it exits after one (0), or after {"event":"error","message":…} (1).
//! Google's robot check (google.*/sorry, a reCAPTCHA page) is never drawn
//! (it shows the computer's address): {"event":"blocked","url":…} (the
//! address asked for), and out (1), --every or not.
//! Google's search pages render in a session of their own that keeps
//! nothing (src/quirk.rs), with the Safari-on-a-Mac user agent.
//!
//! A Google results page's own results also go to DIR/results.json
//! (src/serp.rs reads them from the page's markup): {"results": [{url,
//! title, site, crumb, snippet, icon}], "knowledge": {title, subtitle,
//! description, url, image} or null}; `icon` and `image` are PNG files
//! (the favicons in $XDG_CACHE_HOME/tessera/web/favicons, one per site,
//! from the page's own pictures; a site the page had none for is asked of
//! Google's favicon service through this same session afterwards, each
//! one told as {"event":"icon","index":…,"path":…}). Search draws them as
//! rows of its own (surfaces/spotlight); other engines' pages give none.
//!
//! --keep (Search's web results): after the first render it stays, hidden,
//! with the page loaded, and reads lines on stdin. {"show": {x, y, w, h},
//! "url": …} (a rectangle in the layout, the panel's) moves this very page
//! into a browser window (main.rs's `adopt`: the bar, tabs, keep open, all
//! of it) that grows from the rectangle: nothing loads again. With "url"
//! (a result picked) the window opens that link from the results (Back
//! returns to them), unless a kept window takes it as a tab. The window
//! keeps the session the page rendered in: for Google, one that keeps
//! nothing (fine for a look at search results; a site signed in to in the
//! kept browser isn't signed in here). Its stdin closing (Search closed or
//! another query: Search kills it anyway) ends it while it's hidden; once
//! shown it's an ordinary window. Hidden for more than HIDDEN_MOST: it ends.

use crate::args::{Area, Rect, Render};
use gtk::glib::prelude::ObjectExt;
use gtk::{gdk, gio, glib};
use gtk4 as gtk;
use serde_json::{json, Value};
use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::Duration;
use webkit6::prelude::*;
use webkit6::{LoadEvent, NetworkSession, SnapshotOptions, SnapshotRegion, UserContentManager, WebView};

/// --keep: the longest a page waits hidden for its "show"
const HIDDEN_MOST: Duration = Duration::from_secs(10 * 60);
/// At most this many favicons (and as many pictures) asked for per render
const ASK_ICONS: usize = 6;

/// Phase three, on a Google results page: its results' markup as it is
/// now (the page's scripts have run: lazy pictures are in), without its
/// scripts and styles, for serp.rs to read (`''` on any other page)
const SERP_JS: &str = r#"(function () {
  if (!/(^|\.)google\.[a-z.]+$/.test(location.hostname)) return '';
  var root = document.querySelector('#rcnt') || document.querySelector('#main') || document.body;
  if (!root) return '';
  var c = root.cloneNode(true);
  c.querySelectorAll('script, style, noscript, template, link, meta, iframe, textarea, svg').forEach(function (n) { n.remove(); });
  var h = c.outerHTML;
  return h.length > 4000000 ? h.slice(0, 4000000) : h;
})()"#;

/// A picture to ask for through the session after the render (its row,
/// where it goes, which line tells it)
struct Fetch {
    event: &'static str,
    index: usize,
    url: String,
    file: PathBuf,
}

/// A data: URL's bytes (base64 or plain), None: not one
pub fn data_url_bytes(url: &str) -> Option<Vec<u8>> {
    let rest = url.strip_prefix("data:")?;
    let (head, body) = rest.split_once(',')?;
    if head.ends_with(";base64") {
        base64(body)
    } else {
        Some(crate::nav::decode(body).into_bytes())
    }
}

/// Standard base64 (spaces and padding allowed), None: not base64
pub fn base64(s: &str) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(s.len() * 3 / 4);
    let (mut acc, mut bits) = (0u32, 0u32);
    for c in s.bytes() {
        let v = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' | b'-' => 62,
            b'/' | b'_' => 63,
            b'=' => break,
            b' ' | b'\n' | b'\r' | b'\t' => continue,
            _ => return None,
        } as u32;
        acc = (acc << 6) | v;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
            acc &= (1 << bits) - 1;
        }
    }
    Some(out)
}

/// A site's name for its favicon's file: its host, lower case, nothing but
/// letters, digits, dots and dashes ("" for none)
pub fn icon_host(url: &str) -> String {
    let h = crate::nav::host_of(url).to_ascii_lowercase();
    let h = h.strip_prefix("www.").unwrap_or(&h).to_string();
    if h.is_empty() || h.len() > 200 || !h.chars().all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-') || h.starts_with('.') {
        return String::new();
    }
    h
}

/// Google's favicon service for a site (asked through the render's session)
pub fn icon_service(host: &str) -> String {
    format!("https://www.google.com/s2/favicons?domain={}&sz=64", crate::nav::encode(host))
}

/// stdin's {"show": {x, y, w, h}, "url": …}: where the window grows from
/// (layout px) and the link to open in it (None: the page as it is)
pub fn show_line(line: &str) -> Option<(Rect, Option<String>)> {
    let v: Value = serde_json::from_str(line.trim()).ok()?;
    let s = v.get("show")?;
    let n = |k: &str| s[k].as_f64().filter(|x| x.is_finite() && x.abs() < 1e6).map(|x| x.round() as i32);
    let r = Rect { x: n("x")?, y: n("y")?, w: n("w")?, h: n("h")? };
    if r.w <= 0 || r.h <= 0 {
        return None;
    }
    let url = v["url"].as_str().map(str::trim).filter(|u| crate::nav::is_http(u) && !u.chars().any(char::is_control)).map(str::to_string);
    Some((r, url))
}

/// After the page has loaded: a moment for its scripts to finish drawing
const SETTLE: Duration = Duration::from_millis(400);
/// Until then, looked at this often: is the element there, the fonts in?
/// (a results page streams its results in after it says it has loaded)
const POLL: Duration = Duration::from_millis(250);
/// and drawn as it is after this long
const READY_MOST: Duration = Duration::from_secs(6);

/// Ready to draw: loaded, its fonts in, and the element asked for there
const READY_JS: &str = r#"(function (sel) {
  var el = null;
  try { el = sel ? document.querySelector(sel) : document.body; } catch (e) { el = document.body; }
  return document.readyState === 'complete' && !!el && (!document.fonts || document.fonts.status === 'loaded') ? 'yes' : 'no';
})"#;
/// After it scrolled to the area: a moment for the scroll to take
const SCROLLED: Duration = Duration::from_millis(120);
/// A page that never finishes loading is drawn as it is by then
const GIVE_UP: Duration = Duration::from_secs(15);

/// Phase one, in the page: where the area is (page CSS px), the page
/// scrolled to it; with a selector, what's fixed to the window (a cookie
/// bar, a sign-in prompt, a sticky header) hidden so it can't cover it
const MEASURE_JS: &str = r#"(function (c) {
  var a = null, el = null;
  if (c.selector) {
    try { el = document.querySelector(c.selector); } catch (e) { el = null; }
    if (el) {
      var b = el.getBoundingClientRect();
      if (b.width > 0 && b.height > 0) {
        a = { x: b.left + scrollX, y: b.top + scrollY, w: b.width, h: b.height };
        var all = document.body ? document.body.querySelectorAll('*') : [];
        for (var i = 0; i < all.length; i++) {
          var n = all[i];
          if (el.contains(n) || n.contains(el)) continue;
          var p = getComputedStyle(n).position;
          if (p === 'fixed' || p === 'sticky') n.style.setProperty('visibility', 'hidden', 'important');
        }
      }
    }
  }
  if (!a && c.clip) a = { x: c.clip[0], y: c.clip[1], w: c.clip[2], h: c.clip[3] };
  if (!a) a = { x: 0, y: 0, w: innerWidth, h: c.height };
  a.h = Math.min(a.h, c.height);
  window.scrollTo(0, Math.max(0, a.y));
  return JSON.stringify({ x: a.x, y: a.y, w: a.w, h: a.h, found: !!a && (!c.selector || !!el) });
})"#;

/// Phase two: the area where the window shows it now, and the links in it
/// (CSS px from the area's top-left, cut to it); a Google results page's
/// results with their titles, addresses and snippets
const LINKS_JS: &str = r#"(function (A) {
  var ox = A.x - scrollX, oy = A.y - scrollY;
  var google = /(^|\.)google\.[a-z.]+$/.test(location.hostname);
  function clean(h) {
    try {
      var u = new URL(h, location.href);
      if (google && u.pathname === '/url') {
        var q = u.searchParams.get('q') || u.searchParams.get('url');
        if (q) return q;
      }
      return u.href;
    } catch (e) { return h; }
  }
  function text(s) { return (s || '').replace(/\s+/g, ' ').trim(); }
  var results = new Map();
  if (google) {
    document.querySelectorAll('a h3').forEach(function (h3) {
      var a = h3.closest('a');
      if (!a || results.has(a)) return;
      var n = a, snip = '';
      for (var k = 0; k < 6 && n && !snip; k++) {
        n = n.parentElement;
        if (!n) break;
        var s = n.querySelector('.VwiC3b, [data-sncf], [style*="line-clamp"]');
        if (s && !a.contains(s)) snip = s.innerText;
      }
      results.set(a, { title: text(h3.innerText), url: clean(a.href), snippet: text(snip).slice(0, 320) });
    });
  }
  var out = [];
  document.querySelectorAll('a[href]').forEach(function (a) {
    var href = clean(a.href);
    if (!/^https?:/i.test(href)) return;
    var b = a.getBoundingClientRect();
    if (b.width < 2 || b.height < 2) return;
    var x = b.left - ox, y = b.top - oy;
    var x0 = Math.max(0, x), y0 = Math.max(0, y);
    var x1 = Math.min(A.w, x + b.width), y1 = Math.min(A.h, y + b.height);
    if (x1 - x0 < 2 || y1 - y0 < 2) return;
    if (getComputedStyle(a).visibility === 'hidden') return;
    var e = { x: x0, y: y0, w: x1 - x0, h: y1 - y0, href: href, title: text(a.innerText || a.getAttribute('aria-label') || a.title).slice(0, 200) };
    var r = results.get(a);
    if (r) { e.result = true; e.title = r.title; e.url = r.url; e.snippet = r.snippet; }
    out.push(e);
  });
  // the page's words (the assistant reads them): the article or main part, else the body
  var main = document.querySelector('article, main, [role=main]') || document.body;
  var words = ((main && main.innerText) || '').slice(0, 40000);
  return JSON.stringify({ ox: ox, oy: oy, vw: innerWidth, links: out, text: words });
})"#;

/// The area, from phase one
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Found {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

/// A rectangle in the picture's pixels, inside it (None: nothing left)
pub fn crop(ox: f64, oy: f64, w: f64, h: f64, k: f64, tex_w: i32, tex_h: i32) -> Option<(i32, i32, i32, i32)> {
    let x0 = ((ox * k).round() as i32).clamp(0, tex_w);
    let y0 = ((oy * k).round() as i32).clamp(0, tex_h);
    let x1 = (((ox + w) * k).round() as i32).clamp(0, tex_w);
    let y1 = (((oy + h) * k).round() as i32).clamp(0, tex_h);
    (x1 - x0 >= 1 && y1 - y0 >= 1).then_some((x0, y0, x1 - x0, y1 - y0))
}

/// links.json's entries: the page's (CSS px from the area's corner) in the
/// picture's pixels, cut to the picture (`pw` × `ph`)
pub fn links_in_picture(links: &[Value], k: f64, pw: i32, ph: i32) -> Vec<Value> {
    let mut out = Vec::new();
    for l in links {
        let f = |n: &str| l[n].as_f64().unwrap_or(0.0);
        let (x0, y0) = ((f("x") * k).round().max(0.0), (f("y") * k).round().max(0.0));
        let (x1, y1) = (((f("x") + f("w")) * k).round().min(pw as f64), ((f("y") + f("h")) * k).round().min(ph as f64));
        if x1 - x0 < 1.0 || y1 - y0 < 1.0 {
            continue;
        }
        let href = l["href"].as_str().unwrap_or("");
        if !crate::nav::is_http(href) {
            continue;
        }
        let mut e = json!({"x": x0 as i64, "y": y0 as i64, "w": (x1 - x0) as i64, "h": (y1 - y0) as i64, "href": href, "title": l["title"].as_str().unwrap_or("")});
        if l["result"].as_bool() == Some(true) {
            e["result"] = json!(true);
            e["url"] = json!(l["url"].as_str().filter(|u| crate::nav::is_http(u)).unwrap_or(href));
            e["snippet"] = json!(l["snippet"].as_str().unwrap_or(""));
        }
        out.push(e);
    }
    out
}

/// The page's settings for phase one
fn measure_cfg(r: &Render) -> Value {
    let (clip, selector) = match &r.area {
        Area::Top => (Value::Null, Value::Null),
        Area::Clip(c) => (json!([c.x, c.y, c.w, c.h]), Value::Null),
        Area::Selector(s) => (Value::Null, json!(s)),
    };
    json!({"height": r.height, "clip": clip, "selector": selector})
}

/// Write a file whole: a new one beside it, moved over it
fn write_whole(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let tmp = path.with_extension("tmp");
    std::fs::write(&tmp, bytes)?;
    std::fs::rename(&tmp, path)
}

struct R {
    cfg: Render,
    view: WebView,
    /// the view's session and content (--keep: the window takes them)
    session: NetworkSession,
    content: UserContentManager,
    /// Google's results as Safari on a Mac (src/quirk.rs)
    quirk: Rc<crate::quirk::Quirk>,
    // (never shown: it only holds the view, as a window holds a page)
    window: gtk::Window,
    main_loop: glib::MainLoop,
    /// the render's own signals on the view (let go when it's shown)
    handlers: RefCell<Vec<glib::SignalHandlerId>>,
    /// --keep: shown in a window (no more renders, no more lines)
    shown: Cell<bool>,
    /// that window
    app: RefCell<Option<Rc<crate::App>>>,
    /// the favicons being asked for
    downloads: RefCell<Vec<webkit6::Download>>,
    /// this load's number: a newer load (--every) makes an older render stop
    pass: Cell<u64>,
    /// a render of this load is under way or done
    taken: Cell<u64>,
    /// how it ended: 0 still going, 1 rendered, 2 failed
    code: Cell<i32>,
}

impl R {
    fn shot_path(&self) -> PathBuf {
        self.cfg.out.join("shot.png")
    }
    fn text_path(&self) -> PathBuf {
        self.cfg.out.join("text.txt")
    }
    fn links_path(&self) -> PathBuf {
        self.cfg.out.join("links.json")
    }
    fn results_path(&self) -> PathBuf {
        self.cfg.out.join("results.json")
    }

    /// Lay the page out at the size asked for: the view's allocation (an
    /// unshown window is never laid out, so it's given here)
    fn size(&self) {
        let w = ((self.cfg.width as f64) * self.cfg.scale).round() as i32;
        let h = ((self.cfg.height as f64) * self.cfg.scale).round() as i32;
        self.view.set_size_request(w, h);
        let _ = self.view.measure(gtk::Orientation::Horizontal, -1);
        let _ = self.view.measure(gtk::Orientation::Vertical, w);
        self.view.queue_allocate();
        self.view.allocate(w, h, -1, None);
    }

    /// Google's robot check came: said, never drawn, and out
    fn blocked(self: &Rc<Self>) {
        if self.code.get() != 0 || self.shown.get() {
            return;
        }
        self.taken.set(u64::MAX);
        crate::emit(json!({"event": "blocked", "url": self.cfg.url}));
        self.code.set(2);
        self.main_loop.quit();
    }

    fn fail(self: &Rc<Self>, why: &str) {
        if self.shown.get() {
            return;
        }
        crate::emit(json!({"event": "error", "message": why, "url": self.cfg.url}));
        self.done(false);
    }

    /// One render over: once, then out; with --every, again in a while;
    /// with --keep, rendered, it stays for its "show"
    fn done(self: &Rc<Self>, ok: bool) {
        match self.cfg.every {
            None if self.cfg.keep && ok => self.code.set(1),
            None => {
                self.code.set(if ok { 1 } else { 2 });
                self.main_loop.quit();
            }
            Some(s) => {
                let me = self.clone();
                glib::timeout_add_local_once(Duration::from_secs(s), move || me.load());
            }
        }
    }

    fn load(self: &Rc<Self>) {
        let pass = self.pass.get() + 1;
        self.pass.set(pass);
        self.size();
        self.quirk.set_for(&self.cfg.url);
        self.view.load_uri(&self.cfg.url);
        // (a page that never finishes: drawn as it is)
        let me = self.clone();
        glib::timeout_add_local_once(GIVE_UP, move || me.take(pass));
    }

    /// Render this load (once) when it's ready, a moment after
    fn settle(self: &Rc<Self>) {
        let pass = self.pass.get();
        self.poll(pass, std::time::Instant::now() + READY_MOST);
    }

    fn poll(self: &Rc<Self>, pass: u64, until: std::time::Instant) {
        if pass != self.pass.get() || self.taken.get() >= pass || self.shown.get() {
            return;
        }
        let sel = match &self.cfg.area {
            Area::Selector(s) => json!(s),
            _ => Value::Null,
        };
        let me = self.clone();
        self.view.evaluate_javascript(&format!("{READY_JS}({sel})"), None, Some("tessera-render"), None::<&gio::Cancellable>, move |r| {
            let ready = r.is_ok_and(|v| v.to_str().as_str() == "yes");
            let me2 = me.clone();
            if ready || std::time::Instant::now() >= until {
                glib::timeout_add_local_once(SETTLE, move || me2.take(pass));
            } else {
                glib::timeout_add_local_once(POLL, move || me2.poll(pass, until));
            }
        });
    }

    fn take(self: &Rc<Self>, pass: u64) {
        if pass != self.pass.get() || self.taken.get() >= pass || self.shown.get() {
            return;
        }
        self.taken.set(pass);
        if crate::quirk::is_robot_check(&self.view.uri().map(|s| s.to_string()).unwrap_or_default()) {
            return self.blocked();
        }
        // (a reCAPTCHA form on Google's page: the robot check too)
        let me = self.clone();
        self.view.evaluate_javascript(crate::quirk::CAPTCHA_JS, None, Some("tessera-render"), None::<&gio::Cancellable>, move |r| {
            if r.is_ok_and(|v| v.to_str().as_str() == "yes") {
                me.blocked();
            } else {
                me.measure(pass);
            }
        });
    }

    fn measure(self: &Rc<Self>, pass: u64) {
        if pass != self.pass.get() || self.shown.get() {
            return;
        }
        self.size();
        let script = format!("{MEASURE_JS}({})", measure_cfg(&self.cfg));
        let me = self.clone();
        self.view.evaluate_javascript(&script, None, Some("tessera-render"), None::<&gio::Cancellable>, move |r| {
            let found = r.ok().map(|v| v.to_str().to_string()).and_then(|s| serde_json::from_str::<Value>(&s).ok());
            let Some(f) = found else { return me.fail("the page couldn't be measured") };
            let n = |k: &str| f[k].as_f64().unwrap_or(0.0);
            let area = Found { x: n("x"), y: n("y"), w: n("w"), h: n("h") };
            if area.w < 1.0 || area.h < 1.0 {
                return me.fail("nothing to show in the area asked for");
            }
            let me2 = me.clone();
            glib::timeout_add_local_once(SCROLLED, move || me2.links_then_shoot(pass, area));
        });
    }

    fn links_then_shoot(self: &Rc<Self>, pass: u64, area: Found) {
        if pass != self.pass.get() || self.shown.get() {
            return;
        }
        if crate::quirk::is_robot_check(&self.view.uri().map(|s| s.to_string()).unwrap_or_default()) {
            return self.blocked();
        }
        let script = format!("{LINKS_JS}({})", json!({"x": area.x, "y": area.y, "w": area.w, "h": area.h}));
        let me = self.clone();
        self.view.evaluate_javascript(&script, None, Some("tessera-render"), None::<&gio::Cancellable>, move |r| {
            let got = match r {
                Ok(v) => serde_json::from_str::<Value>(&v.to_str()).unwrap_or(Value::Null),
                Err(e) => {
                    // (the picture still goes out, without its links)
                    eprintln!("tessera-web: the page's links weren't read: {e}");
                    Value::Null
                }
            };
            // (then a results page's markup, for its results: serp.rs)
            let me2 = me.clone();
            me.view.evaluate_javascript(SERP_JS, None, Some("tessera-render"), None::<&gio::Cancellable>, move |h| {
                let html = h.ok().map(|v| v.to_str().to_string()).unwrap_or_default();
                let me3 = me2.clone();
                me2.view.snapshot(SnapshotRegion::Visible, SnapshotOptions::NONE, None::<&gio::Cancellable>, move |shot| match shot {
                    Ok(tex) => me3.write(pass, area, &got, &html, &tex),
                    Err(e) => me3.fail(&format!("the page couldn't be drawn: {e}")),
                });
            });
        });
    }

    /// results.json's value, its favicons written (or found in the cache);
    /// the sites that had none, to ask for (their row's index, their host)
    fn results(&self, serp: &crate::serp::Serp) -> (Value, Vec<Fetch>) {
        results_value(serp, &self.cfg.out, &crate::cache_dir().join("favicons"))
    }

    /// The pictures a results page didn't have in it, asked for through this
    /// render's own session: favicons of Google's service (one per site, kept
    /// in the cache), a result's picture on Google's image server; each one
    /// there is told ({"event":"icon"|"thumb","index","path"}) while the page
    /// is hidden
    fn fetch(self: &Rc<Self>, list: Vec<Fetch>) {
        for f in list.into_iter().take(ASK_ICONS * 2) {
            let part = f.file.with_extension("download");
            let Some(d) = self.session.download_uri(&f.url) else { continue };
            d.set_allow_overwrite(true);
            let to = part.to_string_lossy().into_owned();
            d.connect_decide_destination(move |d, _| {
                d.set_destination(&to);
                true
            });
            let me = self.clone();
            let (event, index, file) = (f.event, f.index, f.file);
            d.connect_finished(move |_| {
                let bytes = std::fs::read(&part).unwrap_or_default();
                let _ = std::fs::remove_file(&part);
                if !bytes.is_empty() && save_png(&bytes, &file) && !me.shown.get() {
                    crate::emit(json!({"event": event, "index": index, "path": file}));
                }
            });
            self.downloads.borrow_mut().push(d);
        }
    }

    /// --keep: stdin's lines, looked at on the main loop
    fn listen(self: &Rc<Self>) {
        use std::io::BufRead;
        let (tx, rx) = std::sync::mpsc::channel::<Option<String>>();
        std::thread::spawn(move || {
            for line in std::io::stdin().lock().lines() {
                let Ok(l) = line else { break };
                if tx.send(Some(l)).is_err() {
                    return;
                }
            }
            let _ = tx.send(None);
        });
        let me = self.clone();
        let since = std::time::Instant::now();
        glib::timeout_add_local(Duration::from_millis(25), move || {
            loop {
                match rx.try_recv() {
                    Ok(Some(line)) => {
                        if let Some((at, url)) = show_line(&line) {
                            me.show(at, url);
                        }
                    }
                    Ok(None) | Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                        // (Search is gone: a hidden page ends; a shown one stays)
                        if !me.shown.get() {
                            me.main_loop.quit();
                        }
                        return glib::ControlFlow::Break;
                    }
                    Err(std::sync::mpsc::TryRecvError::Empty) => break,
                }
            }
            if me.shown.get() {
                return glib::ControlFlow::Break;
            }
            if since.elapsed() > HIDDEN_MOST {
                me.main_loop.quit();
                return glib::ControlFlow::Break;
            }
            glib::ControlFlow::Continue
        });
    }

    /// --keep's "show": this page into a browser window, as it is
    fn show(self: &Rc<Self>, at: Rect, url: Option<String>) {
        if self.shown.replace(true) {
            return;
        }
        // (a result picked while a window is kept open: a tab there, as
        // every link from the shell; this one is done. Not Google's /goto
        // link: it goes only in this page's session)
        let own = url.as_deref().is_some_and(|u| !crate::quirk::wants_safari(u));
        if let (Some(u), Some(sock), true) = (&url, crate::single::sock_path(), own) {
            let h = crate::single::Handover { url: u.clone(), reader: false, token: String::new() };
            if crate::single::send(&sock, &h).is_ok() {
                self.main_loop.quit();
                return;
            }
        }
        // (the render's own handlers let go: the window's take over)
        for id in self.handlers.take() {
            self.view.disconnect(id);
        }
        self.window.set_child(None::<&gtk::Widget>);
        let given = crate::Adopted { view: self.view.clone(), content: self.content.clone(), quirk: self.quirk.clone(), session: self.session.clone() };
        let app = crate::adopt(given, at, url, self.main_loop.clone());
        *self.app.borrow_mut() = Some(app);
        self.window.destroy();
    }

    /// The picture and its links into the folder, then the line on stdout
    fn write(self: &Rc<Self>, pass: u64, area: Found, got: &Value, html: &str, tex: &gdk::Texture) {
        if pass != self.pass.get() || self.shown.get() {
            return;
        }
        // (moved on to the robot check meanwhile: never written)
        if crate::quirk::is_robot_check(&self.view.uri().map(|s| s.to_string()).unwrap_or_default()) {
            return self.blocked();
        }
        let (tw, th) = (tex.width(), tex.height());
        // (picture pixels per CSS px: what the snapshot came out at)
        let vw = got["vw"].as_f64().filter(|v| *v > 0.0).unwrap_or(self.cfg.width as f64);
        let k = tw as f64 / vw;
        let (ox, oy) = (got["ox"].as_f64().unwrap_or(area.x), got["oy"].as_f64().unwrap_or(area.y));
        let Some((x0, y0, cw, ch)) = crop(ox, oy, area.w, area.h, k, tw, th) else { return self.fail("the area asked for is off the page") };
        let stride = tw as usize * 4;
        let mut all = vec![0u8; stride * th as usize];
        tex.download(&mut all, stride);
        let row = cw as usize * 4;
        let mut cut = Vec::with_capacity(row * ch as usize);
        for y in y0..y0 + ch {
            let at = y as usize * stride + x0 as usize * 4;
            cut.extend_from_slice(&all[at..at + row]);
        }
        drop(all);
        let picture = gdk::MemoryTexture::new(cw, ch, gdk::MemoryFormat::B8g8r8a8Premultiplied, &glib::Bytes::from_owned(cut), row);
        if let Err(e) = std::fs::create_dir_all(&self.cfg.out) {
            return self.fail(&format!("{}: {e}", self.cfg.out.display()));
        }
        let png = self.shot_path();
        let tmp = png.with_extension("tmp.png");
        if let Err(e) = picture.save_to_png(&tmp).map_err(|e| e.to_string()).and_then(|_| std::fs::rename(&tmp, &png).map_err(|e| e.to_string())) {
            let _ = std::fs::remove_file(&tmp);
            return self.fail(&format!("the picture wasn't written: {e}"));
        }
        let links = links_in_picture(got["links"].as_array().map(|a| a.as_slice()).unwrap_or(&[]), k, cw, ch);
        let lp = self.links_path();
        if let Err(e) = write_whole(&lp, serde_json::to_string(&links).unwrap_or_else(|_| "[]".into()).as_bytes()) {
            return self.fail(&format!("the links weren't written: {e}"));
        }
        // (the page's words, for the assistant's page reading; written whole too)
        let tp = self.text_path();
        if let Err(e) = write_whole(&tp, got["text"].as_str().unwrap_or("").as_bytes()) {
            return self.fail(&format!("the text wasn't written: {e}"));
        }
        let uri = self.view.uri().map(|s| s.to_string()).unwrap_or_default();
        // (a results page's own results, for Search's rows)
        // (TESSERA_WEB_DUMP=FILE, for fixing serp.rs against a real page: the
        // markup it read, whole, and what it made of it on stderr)
        if let Some(dump) = std::env::var_os("TESSERA_WEB_DUMP").filter(|d| !d.is_empty()) {
            match std::fs::write(&dump, html) {
                Ok(()) => eprintln!("tessera-web: {} bytes of markup in {}", html.len(), std::path::Path::new(&dump).display()),
                Err(e) => eprintln!("tessera-web: the markup wasn't written: {e}"),
            }
            eprintln!("{}", crate::serp::explain(html, &uri));
        }
        let (results, missing) = self.results(&crate::serp::extract(html, &uri));
        let rp = self.results_path();
        if let Err(e) = write_whole(&rp, results.to_string().as_bytes()) {
            return self.fail(&format!("the results weren't written: {e}"));
        }
        crate::emit(json!({"event": "rendered", "png": png, "links": lp, "text": tp, "results": rp, "width": cw, "height": ch, "scale": k, "url": uri}));
        self.fetch(missing);
        self.done(true);
    }
}

/// results.json's value for a page's results: the pictures written into
/// `out` (thumb-N.png, knowledge.png), the favicons into `cache` (one per
/// site, kept); the ones the page didn't have, to ask for afterwards
fn results_value(serp: &crate::serp::Serp, out: &Path, cache: &Path) -> (Value, Vec<Fetch>) {
    let _ = std::fs::create_dir_all(cache);
    let mut fetch = Vec::new();
    let mut rows = Vec::new();
    for (i, h) in serp.results.iter().enumerate() {
        // (the favicon: the site's, from the cite line's host; one per site)
        let host = icon_host(&format!("https://{}/", h.host));
        let mut icon = String::new();
        if !host.is_empty() {
            let file = cache.join(format!("{host}.png"));
            let from_page = data_url_bytes(&h.icon).is_some_and(|b| save_png(&b, &file));
            if from_page || file.is_file() {
                icon = file.to_string_lossy().into_owned();
            } else {
                fetch.push(Fetch { event: "icon", index: i, url: icon_service(&host), file });
            }
        }
        // (its own picture: written now, or asked for through the session)
        let file = out.join(format!("thumb-{i}.png"));
        let _ = std::fs::remove_file(&file);
        let mut thumb = String::new();
        if let Some(b) = data_url_bytes(&h.thumb) {
            if save_png(&b, &file) {
                thumb = file.to_string_lossy().into_owned();
            }
        } else if h.thumb.starts_with("https://") {
            fetch.push(Fetch { event: "thumb", index: i, url: h.thumb.clone(), file });
        }
        rows.push(json!({"url": h.url, "link": h.link, "host": h.host, "title": h.title, "site": h.site, "crumb": h.crumb, "snippet": h.snippet, "icon": icon, "thumb": thumb, "media": h.media}));
    }
    let knowledge = serp.knowledge.as_ref().map(|k| {
        let file = out.join("knowledge.png");
        let _ = std::fs::remove_file(&file);
        let mut image = String::new();
        if data_url_bytes(&k.image).is_some_and(|b| save_png(&b, &file)) {
            image = file.to_string_lossy().into_owned();
        } else if k.image.starts_with("https://") {
            // (on Google's image server: asked for too, told as "knowledge")
            fetch.push(Fetch { event: "knowledge", index: 0, url: k.image.clone(), file });
        }
        json!({"title": k.title, "subtitle": k.subtitle, "description": k.description, "url": k.url, "image": image})
    });
    (json!({"results": rows, "knowledge": knowledge, "answer": serp.answer, "chips": serp.chips}), fetch)
}

/// TESSERA_WEB_FIXTURE=DIR (the sandbox's screenshots, tests: never the
/// network): --render loads nothing and serves DIR/results.json (made
/// first from DIR/page.html, a saved results page, when it isn't there:
/// serp.rs's extraction, its pictures written into DIR) after
/// TESSERA_WEB_FIXTURE_MS (1500 by default, to see the shimmer), then
/// with --keep waits for its stdin to close or a "show" (it ends)
pub fn fixture_dir() -> Option<PathBuf> {
    std::env::var_os("TESSERA_WEB_FIXTURE").filter(|d| !d.is_empty()).map(PathBuf::from)
}

/// Make DIR/results.json from DIR/page.html (DIR/url: the page's address,
/// else `url`); its path
pub fn fixture_results(dir: &Path, url: &str) -> Result<PathBuf, String> {
    let results = dir.join("results.json");
    if results.is_file() {
        return Ok(results);
    }
    let html = std::fs::read_to_string(dir.join("page.html")).map_err(|e| format!("{}: {e}", dir.join("page.html").display()))?;
    let page = std::fs::read_to_string(dir.join("url")).ok().map(|u| u.trim().to_string()).filter(|u| !u.is_empty()).unwrap_or_else(|| url.to_string());
    let (v, _) = results_value(&crate::serp::extract(&html, &page), dir, &dir.join("icons"));
    write_whole(&results, v.to_string().as_bytes()).map_err(|e| format!("{}: {e}", results.display()))?;
    Ok(results)
}

fn fixture(cfg: &Render, dir: &Path) -> i32 {
    let results = match fixture_results(dir, &cfg.url) {
        Ok(r) => r,
        Err(e) => {
            crate::emit(json!({"event": "error", "message": e, "url": cfg.url}));
            return 1;
        }
    };
    let ms = std::env::var("TESSERA_WEB_FIXTURE_MS").ok().and_then(|m| m.trim().parse::<u64>().ok()).unwrap_or(1500);
    std::thread::sleep(Duration::from_millis(ms.min(600_000)));
    let shot = dir.join("shot.png");
    let png = if shot.is_file() { shot.to_string_lossy().into_owned() } else { String::new() };
    crate::emit(json!({"event": "rendered", "png": png, "links": dir.join("links.json"), "text": "", "results": results, "width": 0, "height": 0, "scale": 1.0, "url": cfg.url}));
    if cfg.keep {
        use std::io::BufRead;
        for line in std::io::stdin().lock().lines() {
            let Ok(l) = line else { break };
            if show_line(&l).is_some() {
                break;
            }
        }
    }
    0
}

/// --render: 0 rendered, 1 it couldn't (the error is on stdout)
pub fn run(cfg: Render) -> i32 {
    if let Some(dir) = fixture_dir() {
        return fixture(&cfg, &dir);
    }
    let palette = crate::theme::current();
    if let Some(s) = gtk::Settings::default() {
        // (a page that follows the system's light or dark: the shell's)
        s.set_property("gtk-application-prefer-dark-theme", palette.dark);
    }
    let (data, cache) = (crate::data_dir(), crate::cache_dir());
    for d in [&data, &cache] {
        let _ = std::fs::create_dir_all(d);
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(d, std::fs::Permissions::from_mode(0o700));
    }
    let (site, site_cache) = (data.join("site").to_string_lossy().into_owned(), cache.join("site").to_string_lossy().into_owned());
    // (Google's search: a session that keeps nothing, as a clean one got
    // results where this program's own was sent to the robot check)
    let google = crate::quirk::wants_safari(&cfg.url);
    let session = if google { NetworkSession::new_ephemeral() } else { NetworkSession::new(Some(site.as_str()), Some(site_cache.as_str())) };
    session.set_itp_enabled(true);
    let content = UserContentManager::new();
    let settings = webkit6::Settings::new();
    settings.set_enable_developer_extras(false);
    settings.set_javascript_can_open_windows_automatically(false);
    settings.set_media_playback_requires_user_gesture(true);
    settings.set_allow_file_access_from_file_urls(false);
    settings.set_allow_universal_access_from_file_urls(false);
    settings.set_enable_smooth_scrolling(false);
    let view = WebView::builder().network_session(&session).user_content_manager(&content).settings(&settings).build();
    // (Google's results as Safari on a Mac, as the browser's: src/quirk.rs)
    let quirk = crate::quirk::Quirk::new(&view, true);
    view.set_is_muted(true);
    view.set_zoom_level(cfg.scale);
    let pg = palette.page;
    view.set_background_color(&gdk::RGBA::new(pg[0] as f32 / 255.0, pg[1] as f32 / 255.0, pg[2] as f32 / 255.0, 1.0));
    // (the window is never presented: no surface, so never on screen)
    let window = gtk::Window::builder().title("Tessera Web render").decorated(false).build();
    window.set_child(Some(&view));
    let main_loop = glib::MainLoop::new(None, false);
    let keep = cfg.keep;
    let r = Rc::new(R {
        cfg,
        view,
        session: session.clone(),
        content: content.clone(),
        quirk,
        window,
        main_loop: main_loop.clone(),
        handlers: RefCell::new(Vec::new()),
        shown: Cell::new(false),
        app: RefCell::new(None),
        downloads: RefCell::new(Vec::new()),
        pass: Cell::new(0),
        taken: Cell::new(0),
        code: Cell::new(0),
    });
    {
        let mut ids = Vec::new();
        let me = r.clone();
        ids.push(r.view.connect_load_changed(move |view, ev| {
            // (sent to Google's robot check: said at once, never drawn)
            if matches!(ev, LoadEvent::Redirected | LoadEvent::Committed) && crate::quirk::is_robot_check(&view.uri().map(|s| s.to_string()).unwrap_or_default()) {
                me.blocked();
                return;
            }
            if ev == LoadEvent::Finished {
                me.settle();
            }
        }));
        let me = r.clone();
        ids.push(r.view.connect_load_failed(move |_, _, _, e| {
            if !e.matches(webkit6::NetworkError::Cancelled) {
                me.taken.set(me.pass.get());
                me.fail(&format!("the page didn't load: {e}"));
            }
            true
        }));
        // (no new windows, no dialogs: nobody would see them)
        ids.push(r.view.connect_create(|_, _| None));
        ids.push(r.view.connect_script_dialog(|_, d| {
            d.close();
            true
        }));
        ids.push(r.view.connect_decide_policy(|_, decision, kind| {
            if kind == webkit6::PolicyDecisionType::Response {
                if let Some(d) = decision.downcast_ref::<webkit6::ResponsePolicyDecision>() {
                    if d.is_main_frame_main_resource() && !d.is_mime_type_supported() {
                        // (a download: never here)
                        decision.ignore();
                        return true;
                    }
                }
            }
            false
        }));
        ids.push(r.view.connect_permission_request(|_, req| {
            req.deny();
            true
        }));
        *r.handlers.borrow_mut() = ids;
        // (after the decide-policy above: the agent follows the page's own navigations)
        r.quirk.watch(&r.view);
    }
    if keep {
        r.listen();
    }
    // Once, Google's cookies from before the user agent quirk
    // (src/quirk.rs); then the blocker (as the browser's), then the page
    {
        let me = r.clone();
        // (the session kept on disk only: a Google render's keeps nothing)
        let reset_dir = if google { None } else { Some(data.clone()) };
        let begin = move || {
            let started = Rc::new(Cell::new(false));
            let (s2, me2) = (started.clone(), me.clone());
            crate::with_blocker(&content, move || {
                if !s2.replace(true) {
                    me2.load();
                }
            });
            glib::timeout_add_local_once(Duration::from_millis(1500), move || {
                if !started.replace(true) {
                    me.load();
                }
            });
        };
        match reset_dir {
            Some(d) => crate::quirk::reset_once(&session, &d, begin),
            None => begin(),
        }
    }
    main_loop.run();
    // (shown: the window's history kept, as the browser's own)
    if let Some(app) = r.app.borrow().as_ref() {
        app.save_history();
        return 0;
    }
    if r.code.get() == 1 {
        0
    } else {
        1
    }
}

/// A picture's bytes (PNG, JPEG, …) as a PNG file, written whole
fn save_png(bytes: &[u8], path: &Path) -> bool {
    let Ok(tex) = gdk::Texture::from_bytes(&glib::Bytes::from(bytes)) else { return false };
    // (a lazy picture's 1×1 placeholder is no picture)
    if tex.width() < 8 || tex.height() < 8 || tex.width() > 1024 || tex.height() > 1024 {
        return false;
    }
    let tmp = path.with_extension("tmp.png");
    let ok = tex.save_to_png(&tmp).is_ok() && std::fs::rename(&tmp, path).is_ok();
    if !ok {
        let _ = std::fs::remove_file(&tmp);
    }
    ok
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_fixture_instead_of_the_network() {
        // (TESSERA_WEB_FIXTURE: results.json made from a saved page, once)
        let dir = std::env::temp_dir().join(format!("tessera-web-fixture-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("page.html"), include_str!("fixtures/google-real-2026-11.html")).unwrap();
        std::fs::write(dir.join("url"), "https://www.google.com/search?q=water+lily&hl=en\n").unwrap();
        let r = fixture_results(&dir, "https://www.google.com/search?q=other").unwrap();
        let v: Value = serde_json::from_str(&std::fs::read_to_string(&r).unwrap()).unwrap();
        assert_eq!(v["results"][0]["title"], "Nymphaeaceae");
        assert_eq!(v["knowledge"]["title"], "Water lilies");
        assert!(v["answer"].as_str().unwrap().starts_with("Nymphaeaceae is a family"));
        assert_eq!(v["chips"][1], "Water lily vs lotus");
        // (there already: served as it is)
        std::fs::write(&r, "{\"results\": []}").unwrap();
        assert_eq!(fixture_results(&dir, "x").unwrap(), r);
        assert_eq!(std::fs::read_to_string(&r).unwrap(), "{\"results\": []}");
        let _ = std::fs::remove_dir_all(&dir);
        assert!(fixture_results(Path::new("/nonexistent/tessera"), "x").is_err());
    }

    #[test]
    fn the_area_in_the_picture() {
        // (2 px per CSS px; the area 10 CSS px down, 300 × 200)
        assert_eq!(crop(0.0, 10.0, 300.0, 200.0, 2.0, 1280, 1200), Some((0, 20, 600, 400)));
        // (cut to the picture)
        assert_eq!(crop(0.0, 500.0, 300.0, 200.0, 2.0, 1280, 1200), Some((0, 1000, 600, 200)));
        assert_eq!(crop(0.0, 700.0, 300.0, 200.0, 2.0, 1280, 1200), None);
        assert_eq!(crop(-5.0, 0.0, 10.0, 10.0, 1.0, 100, 100), Some((0, 0, 5, 10)));
    }

    #[test]
    fn links_in_the_pictures_pixels() {
        let l = vec![
            json!({"x": 10, "y": 20, "w": 100, "h": 18, "href": "https://example.com/", "title": "Example"}),
            json!({"x": 0, "y": 290, "w": 50, "h": 30, "href": "https://cut.example/", "title": "Cut"}),
            json!({"x": 0, "y": 400, "w": 50, "h": 30, "href": "https://below.example/", "title": "Below"}),
            json!({"x": 0, "y": 0, "w": 50, "h": 30, "href": "javascript:alert(1)", "title": "Script"}),
            json!({"x": 0, "y": 40, "w": 300, "h": 20, "href": "https://www.google.com/url?q=x", "title": "Water lily", "result": true, "url": "https://en.wikipedia.org/wiki/Nymphaea", "snippet": "A water lily…"}),
        ];
        let out = links_in_picture(&l, 2.0, 600, 600);
        assert_eq!(out.len(), 3);
        assert_eq!(out[0], json!({"x": 20, "y": 40, "w": 200, "h": 36, "href": "https://example.com/", "title": "Example"}));
        assert_eq!((out[1]["y"].as_i64(), out[1]["h"].as_i64()), (Some(580), Some(20)));
        assert_eq!(out[2]["url"], "https://en.wikipedia.org/wiki/Nymphaea");
        assert_eq!(out[2]["result"], true);
        assert_eq!(out[2]["snippet"], "A water lily…");
    }

    #[test]
    fn pictures_in_the_page() {
        assert_eq!(base64("aGVsbG8="), Some(b"hello".to_vec()));
        assert_eq!(base64("aGVs\nbG8"), Some(b"hello".to_vec()));
        assert_eq!(base64("a*b"), None);
        assert_eq!(data_url_bytes("data:image/png;base64,iVBORw0KGgo=").unwrap()[..4], [0x89, b'P', b'N', b'G']);
        assert_eq!(data_url_bytes("data:text/plain,a%20b"), Some(b"a b".to_vec()));
        assert_eq!(data_url_bytes("https://x/y.png"), None);
        assert_eq!(icon_host("https://www.Wikipedia.org/wiki/X"), "wikipedia.org");
        assert_eq!(icon_host("https://a.example:8080/"), "a.example");
        assert_eq!(icon_host("https://../etc/"), "");
        assert_eq!(icon_host("not a url"), "");
        assert_eq!(icon_service("en.wikipedia.org"), "https://www.google.com/s2/favicons?domain=en.wikipedia.org&sz=64");
    }

    #[test]
    fn searchs_line_to_show_the_page() {
        let (r, u) = show_line(r#"{"show": {"x": 100.4, "y": 200, "w": 680, "h": 300}}"#).unwrap();
        assert_eq!(r, Rect { x: 100, y: 200, w: 680, h: 300 });
        assert_eq!(u, None);
        let (_, u) = show_line(r#"{"show": {"x": 0, "y": 0, "w": 1, "h": 1}, "url": "https://en.wikipedia.org/wiki/Nymphaea"}"#).unwrap();
        assert_eq!(u.as_deref(), Some("https://en.wikipedia.org/wiki/Nymphaea"));
        // (only a web link goes with it)
        assert_eq!(show_line(r#"{"show": {"x": 0, "y": 0, "w": 1, "h": 1}, "url": "file:///etc/passwd"}"#).unwrap().1, None);
        assert!(show_line(r#"{"show": {"x": 0, "y": 0, "w": 0, "h": 1}}"#).is_none());
        assert!(show_line(r#"{"hide": true}"#).is_none());
        assert!(show_line("nonsense").is_none());
        assert!(SERP_JS.starts_with("(function () {"));
    }

    #[test]
    fn the_pages_settings() {
        let r = |area: Area| Render { url: "https://a.b".into(), out: "/tmp/x".into(), width: 640, height: 480, area, every: None, scale: 2.0, keep: false };
        assert_eq!(measure_cfg(&r(Area::Top)), json!({"height": 480, "clip": null, "selector": null}));
        assert_eq!(measure_cfg(&r(Area::Selector("#rso".into())))["selector"], "#rso");
        assert_eq!(measure_cfg(&r(Area::Clip(crate::args::Rect { x: 1, y: 2, w: 3, h: 4 })))["clip"], json!([1, 2, 3, 4]));
        // (the scripts take their settings as one JSON value)
        assert!(MEASURE_JS.starts_with("(function (c)") && LINKS_JS.starts_with("(function (A)"));
    }
}
