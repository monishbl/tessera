//! Search's live web results: under the local results, a moment after you
//! stop typing, the engine's results (Google's unless Settings chose
//! another), loaded by `tessera-web --render --keep` out of sight. Google's
//! come as rows of Search's own (results.json: the page's results read from
//! its markup, web/src/serp.rs); any other engine's page, or Google's when
//! none could be read, as a picture of its top, a click going through its
//! links.json. Settings → Default apps, "Web results in Search"
//! (`search.webResults`, on); never for paths, commands or sums
//! (rank::wants_web). One render at a time: a new query stops the last, and
//! closing Search stops it too.
//!
//! The render stays, hidden, with its page loaded (--keep): Expand (or a
//! result picked) tells it to show (`Renderer::show`): that same page moves
//! into a browser window growing from the panel, so nothing loads again,
//! and Search lets it go (`release`) and closes as it appears.

use serde_json::Value;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin};
use std::sync::{Arc, Mutex};

/// How long typing has to stop before the words go out: long enough that
/// a pause mid-word doesn't send each half-typed word (Google takes a burst
/// of searches for a robot and asks for its check)
pub const DEBOUNCE_MS: u64 = 1200;
/// The fewest characters worth a web search (fewer: only the local results)
pub const MIN_CHARS: usize = 3;
/// At most one search this often, and this many a minute; past that the
/// next one waits for its turn instead of going out
pub const MIN_GAP_MS: u64 = 4000;
pub const PER_MINUTE: usize = 5;

/// How long (ms) until the next search may go out, from when the last ones
/// did (`starts`, ms, oldest first) and now: 0, at once
pub fn wait_ms(starts: &[u64], now: u64) -> u64 {
    let mut w = starts.last().map_or(0, |&last| (last + MIN_GAP_MS).saturating_sub(now));
    let recent: Vec<u64> = starts.iter().copied().filter(|&t| t + 60_000 > now).collect();
    if recent.len() >= PER_MINUTE {
        let oldest = recent[recent.len() - PER_MINUTE];
        w = w.max((oldest + 60_000).saturating_sub(now));
    }
    w
}

/// Enough typed for a web search
pub fn long_enough(q: &str) -> bool {
    q.trim().chars().count() >= MIN_CHARS
}
/// The page's width (CSS px): wide enough that Google puts its knowledge
/// panel in a column of its own, so the results' column is the one shown
pub const RENDER_W: i32 = 1200;
/// The most of the results' column shown (CSS px, about what the panel shows)
pub const RENDER_H: i32 = 380;

/// A link in the picture (its pixels), from links.json
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Link {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
    pub href: String,
    pub title: String,
    /// one of the page's search results (its title link)
    pub result: bool,
    pub snippet: String,
}

impl Link {
    /// Where it goes: the result's own address when the page gave it
    pub fn target(&self) -> &str {
        &self.href
    }
    fn contains(&self, x: f32, y: f32) -> bool {
        x >= self.x && x < self.x + self.w && y >= self.y && y < self.y + self.h
    }
}

/// links.json, as tessera-web --render writes it (web/src/render.rs)
pub fn parse_links(v: &Value) -> Vec<Link> {
    let Some(a) = v.as_array() else { return Vec::new() };
    a.iter()
        .filter_map(|l| {
            let f = |k: &str| l[k].as_f64().unwrap_or(0.0) as f32;
            let s = |k: &str| l[k].as_str().unwrap_or("").to_string();
            let result = l["result"].as_bool() == Some(true);
            // (a result's own address when it's there, else the link's)
            let href = if result && tessera_core::weblink::is_web(&s("url")) { s("url") } else { s("href") };
            (tessera_core::weblink::is_web(&href) && f("w") > 0.0 && f("h") > 0.0).then(|| Link { x: f("x"), y: f("y"), w: f("w"), h: f("h"), href, title: s("title"), result, snippet: s("snippet") })
        })
        .collect()
}

/// The link at a point of the picture (its pixels): the smallest one there
pub fn link_at(links: &[Link], x: f32, y: f32) -> Option<&Link> {
    links.iter().filter(|l| l.contains(x, y)).min_by(|a, b| (a.w * a.h).partial_cmp(&(b.w * b.h)).unwrap_or(std::cmp::Ordering::Equal))
}

/// One of the engine's own results, a card on the shelf (results.json);
/// the page's knowledge panel is one too, first (`knowledge`)
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Hit {
    /// where it opens (in the hidden page's session: Google's /goto link
    /// when the page gave no address)
    pub url: String,
    /// the address itself ("" unknown): what leaves the session (a phone)
    pub link: String,
    /// the site's host ("en.wikipedia.org"; "" unknown), its tile's words
    pub host: String,
    pub title: String,
    /// the site's name ("Wikipedia") or the knowledge panel's subtitle
    pub site: String,
    pub snippet: String,
    /// its favicon's file, or ""
    pub icon: String,
    /// its own picture's file (a still, an image; the knowledge panel's), or ""
    pub thumb: String,
    /// a video, a short or a post
    pub media: bool,
    pub knowledge: bool,
}

impl Hit {
    /// The address to share (a phone): the address itself, else where it opens
    pub fn share(&self) -> &str {
        if self.link.is_empty() { &self.url } else { &self.link }
    }
}

/// A results page as Search shows it: the answer, the chips, the cards
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Page {
    pub hits: Vec<Hit>,
    /// Google's own answer (its featured snippet, AI Overview or knowledge
    /// panel's description), "" for none
    pub answer: String,
    /// related searches: a chip each
    pub chips: Vec<String>,
}

/// The most cards on the shelf
pub const MOST_CARDS: usize = 6;
/// The most chips
pub const MOST_CHIPS: usize = 6;

/// results.json, as tessera-web --render writes it (web/src/render.rs): the
/// knowledge panel's card first when there's one, then the results
pub fn parse_results(v: &Value) -> Page {
    let s = |o: &Value, k: &str| o[k].as_str().unwrap_or("").trim().to_string();
    let mut hits = Vec::new();
    let k = &v["knowledge"];
    if k.is_object() && !s(k, "title").is_empty() {
        let url = Some(s(k, "url")).filter(|u| tessera_core::weblink::is_web(u)).unwrap_or_default();
        hits.push(Hit { link: url.clone(), url, title: s(k, "title"), site: s(k, "subtitle"), snippet: s(k, "description"), thumb: s(k, "image"), knowledge: true, ..Default::default() });
    }
    for r in v["results"].as_array().map(|a| a.as_slice()).unwrap_or(&[]) {
        let url = s(r, "url");
        if !tessera_core::weblink::is_web(&url) || s(r, "title").is_empty() {
            continue;
        }
        let link = Some(s(r, "link")).filter(|u| tessera_core::weblink::is_web(u)).unwrap_or_default();
        hits.push(Hit { url, link, host: s(r, "host").trim_start_matches("www.").to_string(), title: s(r, "title"), site: s(r, "site"), snippet: s(r, "snippet"), icon: s(r, "icon"), thumb: s(r, "thumb"), media: r["media"].as_bool() == Some(true), knowledge: false });
    }
    hits.truncate(MOST_CARDS);
    let mut chips: Vec<String> = Vec::new();
    for c in v["chips"].as_array().map(|a| a.as_slice()).unwrap_or(&[]) {
        let c = c.as_str().unwrap_or("").trim().to_string();
        if !c.is_empty() && !chips.iter().any(|x| x.eq_ignore_ascii_case(&c)) {
            chips.push(c);
        }
    }
    chips.truncate(MOST_CHIPS);
    Page { hits, answer: s(v, "answer"), chips }
}

/// A later picture's index (tessera-web's: of the page's results, or
/// KNOWLEDGE for the knowledge panel's) as a card's: the knowledge
/// panel's card comes first, so the results' are one further on
pub const KNOWLEDGE: usize = usize::MAX - 1;
pub fn card_index(hits: &[Hit], i: usize) -> usize {
    let k = hits.first().is_some_and(|h| h.knowledge);
    match i {
        KNOWLEDGE if k => 0,
        KNOWLEDGE => usize::MAX,
        i => i.saturating_add(k as usize),
    }
}

/// The letter a card's tile shows when it has no picture and no favicon:
/// a knowledge panel's title's first, else its site's (or host's), else its
/// title's; upper case
pub fn badge(h: &Hit) -> String {
    let from = if h.knowledge { h.title.as_str() } else if !h.site.is_empty() { h.site.as_str() } else if !h.host.is_empty() { h.host.as_str() } else { h.title.as_str() };
    from.chars().find(|c| c.is_alphanumeric()).map(|c| c.to_uppercase().collect()).unwrap_or_default()
}

/// The answer line when the page has none of its own: where the top
/// results are from ("Top results for “water lily” from Wikipedia,
/// Britannica and RHS"); "" without results
pub fn fallback_answer(query: &str, hits: &[Hit]) -> String {
    let mut from: Vec<String> = Vec::new();
    for h in hits.iter().filter(|h| !h.knowledge) {
        let name = if !h.site.is_empty() { h.site.clone() } else { h.host.clone() };
        if !name.is_empty() && !from.iter().any(|f| f.eq_ignore_ascii_case(&name)) {
            from.push(name);
        }
        if from.len() == 3 {
            break;
        }
    }
    let q = tessera_core::weblink::search::short(query, 40);
    match from.len() {
        0 => String::new(),
        1 => format!("Top results for “{q}” from {}", from[0]),
        n => format!("Top results for “{q}” from {} and {}", from[..n - 1].join(", "), from[n - 1]),
    }
}

/// A card's colour when it has no picture: the favicon's own (its pixels,
/// RGBA, averaged over the coloured ones), deep enough for white words on
/// it; grey for a grey or missing one
pub fn tint(rgba: &[u8]) -> (u8, u8, u8) {
    let (mut r, mut g, mut b, mut n) = (0u64, 0u64, 0u64, 0u64);
    for p in rgba.chunks_exact(4) {
        let (pr, pg, pb, pa) = (p[0] as i32, p[1] as i32, p[2] as i32, p[3]);
        let sat = pr.max(pg).max(pb) - pr.min(pg).min(pb);
        if pa > 128 && sat > 40 {
            r += pr as u64;
            g += pg as u64;
            b += pb as u64;
            n += 1;
        }
    }
    if n == 0 {
        return (0x4a, 0x4f, 0x5a);
    }
    let (r, g, b) = ((r / n) as f32, (g / n) as f32, (b / n) as f32);
    // (deep enough: its lightness at most about 0.42)
    let l = (0.2126 * r + 0.7152 * g + 0.0722 * b) / 255.0;
    let k = if l > 0.42 { 0.42 / l } else { 1.0 };
    ((r * k).round() as u8, (g * k).round() as u8, (b * k).round() as u8)
}

/// The line that shows the hidden page (web/src/render.rs `show_line`):
/// growing from `at` (layout px), `url` opened in it (a result picked)
pub fn show_line(at: (i32, i32, i32, i32), url: Option<&str>) -> String {
    let mut v = serde_json::json!({"show": {"x": at.0, "y": at.1, "w": at.2.max(1), "h": at.3.max(1)}});
    if let Some(u) = url.filter(|u| tessera_core::weblink::is_web(u)) {
        v["url"] = Value::from(u.trim());
    }
    format!("{v}\n")
}

/// The results the arrow keys go through, top to bottom (one per address)
pub fn results(links: &[Link]) -> Vec<usize> {
    let mut idx: Vec<usize> = (0..links.len()).filter(|i| links[*i].result).collect();
    idx.sort_by(|a, b| links[*a].y.partial_cmp(&links[*b].y).unwrap_or(std::cmp::Ordering::Equal).then(links[*a].x.partial_cmp(&links[*b].x).unwrap_or(std::cmp::Ordering::Equal)));
    let mut seen = std::collections::HashSet::new();
    idx.retain(|i| seen.insert(links[*i].href.clone()));
    idx
}

/// The part of the engine's page shown: Google's results column (no
/// header, no side panel); the page's top for the others
pub fn selector(engine: &str) -> Option<&'static str> {
    match engine {
        "google" => Some("#center_col"),
        _ => None,
    }
}

/// tessera-web's arguments for one picture of `url`
pub fn args(engine: &str, url: &str, out: &Path, scale: f32) -> Vec<String> {
    let scale = if scale.is_finite() { scale.clamp(1.0, 2.0) } else { 1.0 };
    let mut a = vec![
        "--render".to_string(),
        url.to_string(),
        "--out".into(),
        out.to_string_lossy().into_owned(),
        "--width".into(),
        RENDER_W.to_string(),
        "--height".into(),
        RENDER_H.to_string(),
        "--scale".into(),
        format!("{scale:.2}"),
        // (it stays with the page, hidden, for Expand: Renderer::show)
        "--keep".into(),
    ];
    if let Some(s) = selector(engine) {
        a.push("--selector".into());
        a.push(s.into());
    }
    a
}

/// Google's robot check (tessera-web --render says `{"event":"blocked"}`
/// for google.*/sorry or a reCAPTCHA page, never a picture of it: it shows
/// the address): no more renders of Google's results for this long, or
/// until you've passed the check in the quick-look browser (it writes
/// `google-ok.json` in its data folder when a Google results page loads
/// there and stays). Meanwhile the panel is the plain "Search Google for …"
pub const BACKOFF_SECS: u64 = 30 * 60;

/// tessera-web's note that Google let it through: {"at": unix seconds}
pub fn google_ok_path() -> PathBuf {
    tessera_core::util::xdg("XDG_DATA_HOME", ".local/share").join("tessera/web/google-ok.json")
}

/// When Google last let the quick-look browser through (unix seconds)
pub fn google_ok_at(text: &str) -> Option<u64> {
    serde_json::from_str::<Value>(text).ok()?["at"].as_u64()
}

/// Backing off Google's results now: blocked within BACKOFF_SECS, and
/// not let through since
pub fn backed_off(blocked_at: Option<u64>, ok_at: Option<u64>, now: u64) -> bool {
    blocked_at.is_some_and(|b| now < b.saturating_add(BACKOFF_SECS) && !ok_at.is_some_and(|o| o >= b))
}

/// Where the pictures go: the session's runtime folder (memory, gone at log out)
pub fn out_dir() -> PathBuf {
    std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from).unwrap_or_else(std::env::temp_dir).join("tessera/search-web")
}

/// The one render process: started for a query, stopped (killed, by its
/// own handle: never a name) when the text changes or Search closes; or
/// shown (its page in a window: `show`) and let go
#[derive(Default)]
pub struct Renderer {
    child: Option<Arc<Mutex<Option<Child>>>>,
    /// its stdin, for "show" (closing it ends a hidden one)
    stdin: Option<ChildStdin>,
}

impl Renderer {
    /// Start one (the last one stopped first). `on_line`: each JSON line it
    /// prints; `on_end`: it ended (after its last line). False: it couldn't start
    pub fn start(&mut self, args: Vec<String>, on_line: impl Fn(Value) + Send + 'static, on_end: impl FnOnce() + Send + 'static) -> bool {
        self.stop();
        let mut child = match tessera_core::weblink::spawn_render_keep(&args) {
            Ok(c) => c,
            Err(_) => return false,
        };
        self.stdin = child.stdin.take();
        let Some(out) = child.stdout.take() else {
            let _ = child.kill();
            let _ = child.wait();
            return false;
        };
        let held = Arc::new(Mutex::new(Some(child)));
        self.child = Some(held.clone());
        std::thread::spawn(move || {
            for line in BufReader::new(out).lines() {
                let Ok(line) = line else { break };
                if let Ok(v) = serde_json::from_str::<Value>(&line) {
                    on_line(v);
                }
            }
            // (its output closed: it ended or was stopped; reaped here)
            let c = held.lock().ok().and_then(|mut g| g.take());
            if let Some(mut c) = c {
                let _ = c.wait();
            }
            on_end();
        });
        true
    }

    /// Still there (not ended): its page can be shown
    pub fn alive(&self) -> bool {
        self.stdin.is_some() && self.child.as_ref().is_some_and(|h| h.lock().map(|g| g.is_some()).unwrap_or(false))
    }

    /// Its page shown in a window (`line`: show_line's), then let go: it's
    /// the browser now, not Search's. False: it's gone (nothing shown)
    pub fn show(&mut self, line: &str) -> bool {
        if !self.alive() {
            return false;
        }
        let ok = self.stdin.as_mut().is_some_and(|s| s.write_all(line.as_bytes()).and_then(|_| s.flush()).is_ok());
        if ok {
            self.release();
        }
        ok
    }

    /// Let it go without stopping it (its thread still reaps it when it ends)
    pub fn release(&mut self) {
        // (its stdin closed: a shown one goes on as a window)
        self.stdin = None;
        self.child = None;
    }

    /// Stop the one running (if any); its thread reaps it
    pub fn stop(&mut self) {
        self.stdin = None;
        if let Some(held) = self.child.take() {
            if let Ok(mut g) = held.lock() {
                if let Some(c) = g.as_mut() {
                    let _ = c.kill();
                }
            }
        }
    }
}

impl Drop for Renderer {
    fn drop(&mut self) {
        self.stop();
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn searches_wait_their_turn() {
        assert_eq!(wait_ms(&[], 100_000), 0);
        // one a moment ago: the rest of the gap
        assert_eq!(wait_ms(&[99_000], 100_000), 3_000);
        assert_eq!(wait_ms(&[90_000], 100_000), 0);
        // five in the last minute: until the oldest of them is a minute old
        let five = [50_000, 60_000, 70_000, 80_000, 90_000];
        assert_eq!(wait_ms(&five, 100_000), 10_000);
        // older ones don't count
        assert_eq!(wait_ms(&[1_000, 2_000, 3_000, 4_000, 90_000], 100_000), 0);
    }

    #[test]
    fn half_a_word_isnt_searched() {
        assert!(!long_enough("if"));
        assert!(!long_enough("  a "));
        assert!(long_enough("ifs"));
        assert_eq!(DEBOUNCE_MS, 1200);
    }

    use super::*;
    use serde_json::json;

    fn links() -> Vec<Link> {
        parse_links(&json!([
            {"x": 0, "y": 70, "w": 1100, "h": 90, "href": "https://www.google.com/goto?url=b", "title": "Second", "result": true, "url": "https://b.example/", "snippet": "B"},
            {"x": 0, "y": 0, "w": 1100, "h": 60, "href": "https://www.google.com/goto?url=a", "title": "First", "result": true, "url": "", "snippet": ""},
            {"x": 20, "y": 10, "w": 100, "h": 20, "href": "https://small.example/", "title": "Small"},
            {"x": 0, "y": 200, "w": 100, "h": 20, "href": "javascript:void(0)", "title": "Script"},
            {"x": 0, "y": 300, "w": 1100, "h": 60, "href": "https://www.google.com/goto?url=b2", "title": "Second again", "result": true, "url": "https://b.example/"},
        ]))
    }

    #[test]
    fn links_from_the_render() {
        let l = links();
        assert_eq!(l.len(), 4);
        // (a result goes to its own address when the page gave it)
        assert_eq!(l[0].target(), "https://b.example/");
        assert_eq!(l[1].target(), "https://www.google.com/goto?url=a");
        assert!(parse_links(&json!({"not": "a list"})).is_empty());
    }

    #[test]
    fn a_click_finds_the_smallest_link_there() {
        let l = links();
        assert_eq!(link_at(&l, 30.0, 15.0).map(|x| x.title.as_str()), Some("Small"));
        assert_eq!(link_at(&l, 500.0, 15.0).map(|x| x.title.as_str()), Some("First"));
        assert_eq!(link_at(&l, 500.0, 100.0).map(|x| x.title.as_str()), Some("Second"));
        assert!(link_at(&l, 500.0, 65.0).is_none());
    }

    #[test]
    fn the_keys_go_through_the_results_in_order() {
        let l = links();
        let r = results(&l);
        // (top to bottom; the same address once)
        assert_eq!(r.iter().map(|i| l[*i].title.as_str()).collect::<Vec<_>>(), ["First", "Second"]);
    }

    #[test]
    fn results_as_cards() {
        let v = json!({
            "results": [
                {"url": "https://www.google.com/goto?url=T1&gsessionid=S", "link": "https://en.wikipedia.org/wiki/Nymphaeaceae", "host": "en.wikipedia.org", "title": "Nymphaeaceae", "site": "Wikipedia", "crumb": "en.wikipedia.org › wiki", "snippet": "A family.", "icon": "/c/en.wikipedia.org.png", "thumb": "/run/thumb-0.png", "media": false},
                {"url": "https://www.google.com/goto?url=T2&gsessionid=S", "link": "", "host": "www.britannica.com", "title": "Water lily | Britannica", "site": "Britannica", "snippet": "", "icon": "", "thumb": ""},
                {"url": "https://www.youtube.com/watch?v=x", "link": "https://www.youtube.com/watch?v=x", "host": "", "title": "Water lily vs lotus", "site": "YouTube", "media": true},
                {"url": "javascript:alert(1)", "title": "Script"},
                {"url": "https://no.title/", "title": " "},
                {"url": "https://d.example/", "title": "D"},
                {"url": "https://e.example/", "title": "E"},
                {"url": "https://f.example/", "title": "F"}
            ],
            "knowledge": {"title": "Water lilies", "subtitle": "Plant", "description": "Nymphaeaceae is…", "url": "https://en.wikipedia.org/wiki/Nymphaeaceae", "image": "/run/k.png"},
            "answer": "Nymphaeaceae is a family of flowering plants.",
            "chips": ["Water lily near me", "water lily NEAR ME", "Nelumbo nucifera", ""]
        });
        let p = parse_results(&v);
        assert_eq!(p.hits.len(), MOST_CARDS);
        assert!(p.hits[0].knowledge && p.hits[0].title == "Water lilies" && p.hits[0].thumb == "/run/k.png" && p.hits[0].site == "Plant");
        assert_eq!(p.hits[1].share(), "https://en.wikipedia.org/wiki/Nymphaeaceae");
        // (no address of its own: shared as where it opens)
        assert_eq!(p.hits[2].share(), "https://www.google.com/goto?url=T2&gsessionid=S");
        assert_eq!(p.hits[2].host, "britannica.com");
        assert!(p.hits[3].media);
        assert!(p.hits.iter().all(|x| x.title != "Script" && !x.title.trim().is_empty()));
        assert_eq!(p.answer, "Nymphaeaceae is a family of flowering plants.");
        assert_eq!(p.chips, ["Water lily near me", "Nelumbo nucifera"]);
        assert_eq!(parse_results(&json!("nonsense")), Page::default());
    }

    #[test]
    fn an_answer_line_of_our_own() {
        let p = parse_results(&json!({"results": [
            {"url": "https://a.example/", "title": "A", "site": "Wikipedia"},
            {"url": "https://b.example/", "title": "B", "site": "", "host": "britannica.com"},
            {"url": "https://c.example/", "title": "C", "site": "wikipedia"},
            {"url": "https://d.example/", "title": "D", "site": "RHS"},
            {"url": "https://e.example/", "title": "E", "site": "Other"}
        ]}));
        assert_eq!(fallback_answer("water lily", &p.hits), "Top results for “water lily” from Wikipedia, britannica.com and RHS");
        assert_eq!(fallback_answer("x", &p.hits[..1]), "Top results for “x” from Wikipedia");
        assert_eq!(fallback_answer("x", &[]), "");
    }

    #[test]
    fn late_pictures_find_their_cards() {
        let p = parse_results(&json!({
            "results": [{"url": "https://a.example/", "title": "A", "site": "Wikipedia"}, {"url": "https://b.example/", "title": "B", "host": "britannica.com"}],
            "knowledge": {"title": "Water lilies", "subtitle": "Plant", "description": "", "url": "", "image": ""}
        }));
        // (the knowledge panel's card first: the results' one further on)
        assert_eq!(card_index(&p.hits, 0), 1);
        assert_eq!(card_index(&p.hits, 1), 2);
        assert_eq!(card_index(&p.hits, KNOWLEDGE), 0);
        let plain = &p.hits[1..];
        assert_eq!(card_index(plain, 0), 0);
        assert!(card_index(plain, KNOWLEDGE) >= plain.len());
        assert!(card_index(plain, usize::MAX) >= plain.len());
        assert_eq!(badge(&p.hits[0]), "W");
        assert_eq!(badge(&p.hits[1]), "W");
        assert_eq!(badge(&p.hits[2]), "B");
        assert_eq!(badge(&Hit { title: "«élan»".into(), ..Default::default() }), "É");
        assert_eq!(badge(&Hit::default()), "");
    }

    #[test]
    fn a_cards_colour_from_its_favicon() {
        // (red and white pixels: the red, deepened)
        let px = [255u8, 0, 0, 255, 255, 255, 255, 255, 250, 10, 10, 255, 0, 0, 0, 0];
        let (r, g, b) = tint(&px);
        assert!(r > 150 && g < 20 && b < 20, "{r} {g} {b}");
        // (yellow is deepened to keep white words readable)
        let (r, g, _) = tint(&[255, 230, 0, 255]);
        assert!(((0.2126 * r as f32 + 0.7152 * g as f32) / 255.0) <= 0.43);
        // (grey or nothing: the grey)
        assert_eq!(tint(&[128, 128, 128, 255]), (0x4a, 0x4f, 0x5a));
        assert_eq!(tint(&[]), (0x4a, 0x4f, 0x5a));
    }

    #[test]
    fn the_line_that_shows_the_page() {
        let l = show_line((10, 20, 680, 300), None);
        assert!(l.ends_with('\n'));
        let v: Value = serde_json::from_str(l.trim()).unwrap();
        assert_eq!(v, json!({"show": {"x": 10, "y": 20, "w": 680, "h": 300}}));
        let v: Value = serde_json::from_str(show_line((0, 0, 0, 0), Some("https://a.example/")).trim()).unwrap();
        assert_eq!(v["url"], "https://a.example/");
        assert_eq!(v["show"]["w"], 1);
        let v: Value = serde_json::from_str(show_line((0, 0, 5, 5), Some("file:///etc/passwd")).trim()).unwrap();
        assert!(v.get("url").is_none());
        // (nothing running: nothing shown)
        let mut r = Renderer::default();
        assert!(!r.alive() && !r.show(&l));
    }

    #[test]
    fn google_is_left_alone_for_a_while_after_its_robot_check() {
        let b = 1_000_000;
        // never blocked: renders as usual
        assert!(!backed_off(None, None, b));
        // blocked: 30 minutes off
        assert!(backed_off(Some(b), None, b));
        assert!(backed_off(Some(b), None, b + BACKOFF_SECS - 1));
        assert!(!backed_off(Some(b), None, b + BACKOFF_SECS));
        // passed the check in the browser since: renders again
        assert!(!backed_off(Some(b), Some(b + 60), b + 61));
        // a pass from before the block doesn't count
        assert!(backed_off(Some(b), Some(b - 60), b + 61));
        // google-ok.json
        assert_eq!(google_ok_at(r#"{"at": 1764000000}"#), Some(1_764_000_000));
        assert_eq!(google_ok_at("{}"), None);
        assert_eq!(google_ok_at("not json"), None);
        assert!(google_ok_path().ends_with("tessera/web/google-ok.json"));
    }

    #[test]
    fn what_is_asked_of_tessera_web() {
        let a = args("google", "https://www.google.com/search?q=x", Path::new("/run/user/1/tessera/search-web"), 1.25);
        assert_eq!(a[..2], ["--render".to_string(), "https://www.google.com/search?q=x".to_string()]);
        assert!(a.windows(2).any(|w| w[0] == "--selector" && w[1] == "#center_col"));
        assert!(a.windows(2).any(|w| w[0] == "--scale" && w[1] == "1.25"));
        assert!(a.windows(2).any(|w| w[0] == "--width" && w[1] == "1200"));
        assert!(a.contains(&"--keep".to_string()));
        let b = args("duckduckgo", "https://duckduckgo.com/?q=x", Path::new("/tmp"), 9.0);
        assert!(!b.contains(&"--selector".to_string()));
        assert!(b.windows(2).any(|w| w[0] == "--scale" && w[1] == "2.00"));
        assert!(out_dir().ends_with("tessera/search-web"));
    }
}
