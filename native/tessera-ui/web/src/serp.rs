//! A results page's own results, read from its markup (src/html.rs), for
//! Search's native rows (surfaces/spotlight: a row per result in
//! Spotlight's own style, not a picture of the page). Google's only: other
//! engines, or Google's markup changing so that nothing here is found,
//! leave Search with the picture.
//!
//! Several ways to find a result, merged and de-duplicated (one per
//! address), so one class name changing at Google doesn't lose them all:
//! 1. a link with a third-level heading inside it (`a h3`: every organic
//!    result's title for years), its result the largest block round it that
//!    holds no other title;
//! 2. a link marked as a title by Google's own name for it
//!    (`jsname="UWckNb"`) or holding a level-3 `role="heading"`;
//! 3. only when those found fewer than two: any link out of Google in a
//!    top-level block of the results, its own words the title.
//! Never an ad (Google's ad blocks, or a block labelled "Sponsored"/"Ad",
//! "Popular products", "In shops nearby"), "People also ask", related
//! searches or the knowledge panel's own links. Videos, short videos and
//! posts (Google's ULSxyf blocks, carousels) are kept as media: results with
//! a picture, for Search's shelf.
//!
//! Google's links (28 Nov, the user's own page): every result's link is
//! /goto?url=<an opaque token>&gsessionid=…, never the address; it goes
//! there in the session the page was loaded in (the render's, which Search
//! shows on Expand). So `url` is that link, made whole, unless the block
//! names the address itself (data-url, data-lpage, data-surl, data-curl:
//! images and videos do); `link` is the address as the cite line writes
//! it when it isn't cut short ("https://en.wikipedia.org › wiki ›
//! Nymphaeaceae"), for what leaves the session (a phone, another window);
//! `host` is the site's (the cite's), for its favicon and its tile.
//!
//! Also read: `answer` (Google's featured snippet or AI Overview, else the
//! knowledge panel's description; "" for none) and `chips` (the page's
//! related searches, "People also search for": its /search?q= links). The snippet: Google's snippet classes, else the longest run
//! of words in the block that isn't the title or the address. The favicon:
//! the small picture Google puts by the site's name (a data: URL here;
//! render.rs writes it out). A knowledge panel's title, subtitle, a short
//! description and its picture come too, only when the title and one of
//! the others are there (`data-attrid`, Google's names for them).

use crate::html::{collapse, Doc};

/// The most results read
pub const MOST: usize = 8;
/// The most chips read
pub const MOST_CHIPS: usize = 8;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Hit {
    pub url: String,
    pub title: String,
    /// the site's name ("Wikipedia"), when the page gives it
    pub site: String,
    /// where on the site: "en.wikipedia.org › wiki › Nymphaea"
    pub crumb: String,
    pub snippet: String,
    /// the site's picture, as the page has it (a data: URL), or ""
    pub icon: String,
    /// the result's own picture (a video's still, an article's image: a
    /// data: or https: URL), or ""
    pub thumb: String,
    /// a video, a short or a post (Google's media blocks), not a page
    pub media: bool,
    /// the address itself, when the page gives it ("" when only Google's
    /// /goto link is known)
    pub link: String,
    /// the site's host ("en.wikipedia.org"), for its favicon and its tile
    pub host: String,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Knowledge {
    pub title: String,
    pub subtitle: String,
    pub description: String,
    /// its source's link (Wikipedia, the official site), or ""
    pub url: String,
    /// its picture (a data: or https: URL), or ""
    pub image: String,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Serp {
    pub results: Vec<Hit>,
    pub knowledge: Option<Knowledge>,
    /// the page's own answer: its featured snippet or AI Overview, else the
    /// knowledge panel's description ("" none)
    pub answer: String,
    /// related searches, "People also search for"
    pub chips: Vec<String>,
}

/// The labels of blocks that aren't results (their heading's words)
const NOT_RESULTS: &[&str] = &[
    "people also ask",
    "related searches",
    "people also search for",
    "sponsored",
    "sponsored results",
    "sponsored products",
    "ads",
    "ad",
    "popular products",
    "in shops nearby",
    "products",
    "things to know",
];

/// Google's own names for the parts that are never results
fn excluded_here(d: &Doc, n: usize) -> bool {
    const IDS: &[&str] = &["tads", "tadsb", "bottomads", "taw", "rhs", "botstuff", "brs", "extrares", "appbar", "top_nav", "searchform"];
    const CLASSES: &[&str] = &["related-question-pair", "uEierd", "commercial-unit-desktop-top", "commercial-unit-desktop-rhs", "cu-container", "pla-unit", "kp-wholepage", "kno-kp", "kp-blk", "xpdopen", "cbphWd", "wQiwMc"];
    const JSNAMES: &[&str] = &["yEVEwb", "Cpkphb", "N760b"];
    const TAGS: &[&str] = &["g-more-link", "g-accordion-expander", "product-viewer-group", "header", "footer", "nav", "form"];
    if d.attr(n, "id").is_some_and(|i| IDS.contains(&i)) {
        return true;
    }
    if TAGS.contains(&d.tag(n)) {
        return true;
    }
    if d.attr(n, "data-text-ad").is_some() || d.attr(n, "data-initq").is_some() || d.attr(n, "data-q").is_some() || d.attr(n, "data-rw").is_some() {
        return true;
    }
    if d.attr(n, "aria-label").is_some_and(|l| matches!(l.trim().to_ascii_lowercase().as_str(), "ads" | "sponsored" | "people also ask")) {
        return true;
    }
    if d.attr(n, "jsname").is_some_and(|j| JSNAMES.contains(&j)) {
        return true;
    }
    d.attr(n, "class").is_some_and(|c| c.split_ascii_whitespace().any(|x| CLASSES.contains(&x)))
}

/// A heading that labels a block as not results ("People also ask")
fn labels_non_result(d: &Doc, n: usize) -> bool {
    let heading = matches!(d.tag(n), "h1" | "h2" | "h4" | "span" | "div") && (d.tag(n).starts_with('h') || d.attr(n, "role") == Some("heading"));
    heading && {
        let t = d.text(n).to_ascii_lowercase();
        let t = t.trim_end_matches(['·', ':', ' ']);
        NOT_RESULTS.contains(&t)
    }
}

/// A title link: a link with a level-3 heading in it, or Google's name for one
fn is_title(d: &Doc, n: usize) -> bool {
    d.tag(n) == "a" && (d.first(n, heading).is_some() || d.attr(n, "jsname") == Some("UWckNb"))
}

fn heading(d: &Doc, n: usize) -> bool {
    d.tag(n) == "h3" || (d.attr(n, "role") == Some("heading") && d.attr(n, "aria-level") == Some("3"))
}

/// Every node in a part that is never a result
fn excluded_set(d: &Doc, root: usize) -> Vec<bool> {
    let mut out = vec![false; d.nodes.len()];
    let mark = |out: &mut Vec<bool>, n: usize| {
        out[n] = true;
        for x in d.descendants(n) {
            out[x] = true;
        }
    };
    let list = d.by_id("rso").filter(|r| d.within(*r, root)).unwrap_or(root);
    let titles = d.find(root, is_title);
    let mut labels = Vec::new();
    for n in d.descendants(root) {
        if out[n] || !d.is_element(n) {
            continue;
        }
        if excluded_here(d, n) {
            mark(&mut out, n);
        } else if ad_label(d, n) {
            labels.push(n);
        }
    }
    // (an ad's label: its block, the largest round it with one title at most)
    for n in labels {
        let block = climb(d, n, list, |p| titles.iter().filter(|t| d.within(**t, p)).count() > 1);
        mark(&mut out, block);
    }
    // (a labelled block, "People also ask", "Top stories": the largest round
    // its heading that holds no result's address line)
    for n in d.find(root, labels_non_result) {
        let block = climb(d, n, list, |p| d.first(p, |d, x| d.tag(x) == "cite").is_some());
        mark(&mut out, block);
    }
    out
}

/// From `n` up, while the next ancestor isn't the list (or the page) and
/// `stop` says no to it: the last one reached
fn climb(d: &Doc, n: usize, list: usize, stop: impl Fn(usize) -> bool) -> usize {
    let mut c = n;
    while let Some(p) = d.parent(c) {
        if p == list || p == 0 || stop(p) {
            break;
        }
        c = p;
    }
    c
}

/// A small tag that says "Sponsored" or "Ad" (an ad's label)
fn ad_label(d: &Doc, n: usize) -> bool {
    if !matches!(d.tag(n), "span" | "div") {
        return false;
    }
    let only_text = d.nodes[n].children.iter().all(|c| d.nodes[*c].tag.is_empty() || d.tag(*c) == "span");
    only_text && matches!(d.text(n).as_str(), "Sponsored" | "Ad" | "Ads" | "Sponsored result" | "Sponsored results")
}

/// A link's address as the result's own: Google's /url?q= unwrapped,
/// relative ones made whole
pub fn clean_url(href: &str, page: &str) -> String {
    let h = href.trim();
    let origin = page.split_once("://").map(|(s, rest)| format!("{s}://{}", rest.split(['/', '?', '#']).next().unwrap_or(""))).unwrap_or_else(|| "https://www.google.com".into());
    let abs = if h.starts_with("//") {
        format!("https:{h}")
    } else if h.starts_with('/') {
        format!("{origin}{h}")
    } else {
        h.to_string()
    };
    let path = abs.split_once("://").map(|(_, r)| r.find('/').map_or("", |i| &r[i..])).unwrap_or("");
    if crate::quirk::wants_safari(&abs) && (path.starts_with("/url?") || path.starts_with("/url&")) {
        let query = path.split_once('?').map_or("", |(_, q)| q);
        for part in query.split('&') {
            if let Some(v) = part.strip_prefix("q=").or_else(|| part.strip_prefix("url=")) {
                let u = crate::nav::decode(v);
                if crate::nav::is_http(&u) {
                    return u;
                }
            }
        }
    }
    abs
}

/// One address per result: without its fragment and a trailing slash
fn key_of(url: &str) -> String {
    let u = url.split('#').next().unwrap_or("");
    let u = u.trim_end_matches('/');
    u.strip_prefix("https://").or_else(|| u.strip_prefix("http://")).unwrap_or(u).trim_start_matches("www.").to_ascii_lowercase()
}

/// "en.wikipedia.org › wiki › Nymphaea" from an address
pub fn crumb_of(url: &str) -> String {
    let rest = url.split_once("://").map_or(url, |(_, r)| r);
    let rest = rest.split(['?', '#']).next().unwrap_or("");
    let mut parts = rest.split('/').filter(|p| !p.is_empty());
    let host = parts.next().unwrap_or("").trim_start_matches("www.").to_string();
    let path: Vec<String> = parts.take(3).map(|p| crate::nav::decode(p).replace(['_', '-'], " ")).filter(|p| !p.trim().is_empty()).collect();
    let mut out = host;
    for p in path {
        let p: String = p.chars().take(28).collect();
        out.push_str(" › ");
        out.push_str(p.trim());
    }
    out
}

/// Google's address line (`cite`): "https://en.wikipedia.org › wiki"
/// written as the crumb ("en.wikipedia.org › wiki")
fn tidy_cite(cite: &str) -> String {
    let c = collapse(cite);
    let c = c.strip_prefix("https://").or_else(|| c.strip_prefix("http://")).unwrap_or(&c);
    c.trim_start_matches("www.").to_string()
}

/// The largest block round `a` (up to `root`) that holds no other title
fn block_of(d: &Doc, a: usize, root: usize, titles: &[usize]) -> usize {
    let mut best = a;
    let mut c = a;
    for _ in 0..10 {
        let Some(p) = d.parent(c) else { break };
        if p == root || p == 0 {
            break;
        }
        let others = titles.iter().any(|t| *t != a && d.within(*t, p));
        if others {
            break;
        }
        best = p;
        c = p;
    }
    best
}

/// A result's snippet in its block: Google's snippet classes, else the
/// longest run of words that isn't the title or the address
fn snippet_in(d: &Doc, block: usize, a: usize) -> String {
    const CLASSES: &[&str] = &["VwiC3b", "IsZvec", "lEBKkf", "ITZIwc", "yXK7lf", "s3v9rd", "st"];
    let marked = d.first(block, |d, n| !d.within(n, a) && (CLASSES.iter().any(|c| d.has_class(n, c)) || d.attr(n, "data-sncf").is_some() || d.attr(n, "style").is_some_and(|s| s.contains("line-clamp"))));
    if let Some(s) = marked {
        let t = d.text(s);
        if !t.is_empty() {
            return t;
        }
    }
    // (else the longest block of words of its own)
    let mut best = String::new();
    for n in d.find(block, |d, n| matches!(d.tag(n), "div" | "span" | "p") && !d.within(n, a)) {
        if d.first(n, |d, x| d.tag(x) == "cite").is_some() || d.within(a, n) {
            continue;
        }
        // (only the innermost: a block of runs, not of other blocks)
        if d.first(n, |d, x| d.tag(x) == "div").is_some() {
            continue;
        }
        let t = d.text(n);
        if t.chars().count() >= 40 && t.chars().count() > best.chars().count() {
            best = t;
        }
    }
    best
}

/// The small picture by the site's name (a favicon), as the page has it
fn icon_in(d: &Doc, block: usize) -> String {
    let src = |n: usize| d.attr(n, "src").filter(|s| s.starts_with("data:image/") || s.starts_with("https://")).or_else(|| d.attr(n, "data-src").filter(|s| s.starts_with("data:image/"))).map(str::to_string);
    let small = |n: usize| matches!(img_size(d, n), (Some(w), Some(h)) if w <= 32 && h <= 32);
    let imgs = d.find(block, |d, n| d.tag(n) == "img");
    let pick = imgs.iter().find(|n| d.has_class(**n, "XNo5Ab")).or_else(|| imgs.iter().find(|n| small(**n)));
    pick.and_then(|n| src(*n)).unwrap_or_default()
}

/// A picture's size as its attributes or style give it (CSS px)
fn img_size(d: &Doc, n: usize) -> (Option<u32>, Option<u32>) {
    let num = |v: &str| v.trim().trim_end_matches("px").trim().parse::<f32>().ok().map(|x| x as u32);
    let style = d.attr(n, "style").unwrap_or("");
    let from_style = |k: &str| style.split(';').filter_map(|p| p.split_once(':')).find(|(a, _)| a.trim() == k).and_then(|(_, v)| num(v));
    (d.attr(n, "width").and_then(num).or_else(|| from_style("width")), d.attr(n, "height").and_then(num).or_else(|| from_style("height")))
}

/// The result's own picture: a big one in its block (not the favicon): a
/// video's still, an article's image
fn thumb_in(d: &Doc, block: usize) -> String {
    let imgs = d.find(block, |d, n| d.tag(n) == "img" && !d.has_class(n, "XNo5Ab"));
    let big = |n: usize| match img_size(d, n) {
        (Some(w), Some(h)) => w >= 40 && h >= 40,
        _ => d.attr(n, "id").is_some_and(|i| i.starts_with("dimg_")) || d.ancestors(n).iter().take(4).any(|a| d.attr(*a, "style").is_some_and(|s| s.contains("height:") && !s.contains("height:16px") && !s.contains("height:18px") && !s.contains("height:26px"))),
    };
    imgs.into_iter()
        .filter(|n| big(*n))
        .find_map(|n| {
            let s = d.attr(n, "src").unwrap_or("");
            // (a lazy picture's placeholder is a tiny gif: not one)
            let real = (s.starts_with("data:image/") && !s.starts_with("data:image/gif") && s.len() > 200) || s.starts_with("https://");
            real.then(|| s.to_string())
        })
        .unwrap_or_default()
}

fn site_in(d: &Doc, block: usize) -> String {
    if let Some(n) = d.first(block, |d, n| d.has_class(n, "VuuXrf")) {
        return d.text(n);
    }
    // (a video's or a post's: "YouTube · The channel")
    d.first(block, |d, n| d.has_class(n, "E51IV")).map(|n| d.text(n).split('·').next().unwrap_or("").trim().to_string()).unwrap_or_default()
}

/// The address a block names itself (images and videos do)
fn named_link(d: &Doc, block: usize) -> String {
    let attrs = ["data-url", "data-lpage", "data-surl", "data-curl"];
    std::iter::once(block)
        .chain(d.descendants(block))
        .filter(|n| d.is_element(*n))
        .find_map(|n| attrs.iter().find_map(|k| d.attr(n, k).filter(|u| crate::nav::is_http(u) && !u.contains("gstatic.com/")).map(str::to_string)))
        .unwrap_or_default()
}

/// The address a cite line writes, when it isn't cut short:
/// "https://en.wikipedia.org › wiki › Nymphaeaceae" → https://en.wikipedia.org/wiki/Nymphaeaceae
pub fn cite_link(cite: &str) -> String {
    let c = collapse(cite);
    if c.contains('…') || c.contains("...") || !c.starts_with("http") {
        return String::new();
    }
    let parts: Vec<&str> = c.split('›').map(str::trim).filter(|p| !p.is_empty()).collect();
    let Some((head, rest)) = parts.split_first() else { return String::new() };
    if head.contains(' ') || rest.iter().any(|p| p.contains(' ') || p.contains('/')) {
        return String::new();
    }
    let mut u = head.trim_end_matches('/').to_string();
    for p in rest {
        u.push('/');
        u.push_str(p);
    }
    if crate::nav::is_http(&u) {
        u
    } else {
        String::new()
    }
}

/// The host a cite line starts with ("" none)
fn cite_host(cite: &str) -> String {
    let c = collapse(cite);
    let first = c.split('›').next().unwrap_or("").trim();
    let h = crate::nav::host_of(if first.contains("://") { first.to_string() } else { format!("https://{first}") }.as_str());
    if h.contains('.') && !h.contains(' ') {
        h
    } else {
        String::new()
    }
}

/// Google's own /goto link (it goes to the result in the page's session)
fn is_goto(url: &str) -> bool {
    crate::quirk::wants_safari(url) && url.split_once("://").and_then(|(_, r)| r.find('/').map(|i| &r[i..])).is_some_and(|p| p.starts_with("/goto?"))
}

/// In one of Google's media blocks (videos, shorts, posts, carousels)
fn in_media(d: &Doc, n: usize) -> bool {
    d.ancestors(n).iter().any(|a| d.has_class(*a, "ULSxyf") || matches!(d.tag(*a), "g-scrolling-carousel" | "g-section-with-header" | "inline-video" | "g-inner-card"))
}

/// Where the results are: the results' column (or the whole page)
fn root_of(d: &Doc) -> usize {
    ["rso", "search", "center_col", "rcnt", "main"].iter().find_map(|id| d.by_id(id)).unwrap_or(0)
}

/// A result's address that's worth a row: a web page, not Google's own
/// search (its /goto link to a result is one)
fn worth(url: &str) -> bool {
    crate::nav::is_http(url) && (!crate::quirk::wants_safari(url) || is_goto(url))
}

/// What extract makes of a page, for TESSERA_WEB_DUMP (stderr): where it
/// looked, the titles it saw, which were left out and why
pub fn explain(html: &str, page: &str) -> String {
    let d = Doc::parse(html);
    let root = root_of(&d);
    let excluded = excluded_set(&d, root);
    let mut out = format!(
        "serp: {} nodes; root <{} id={:?}>; #rso {}; a: {}; h3: {}; role=heading lvl3: {}; cite: {}; excluded nodes: {}\n",
        d.nodes.len(),
        d.tag(root),
        d.attr(root, "id").unwrap_or(""),
        if d.by_id("rso").is_some() { "found" } else { "missing" },
        d.find(0, |d, n| d.tag(n) == "a").len(),
        d.find(0, |d, n| d.tag(n) == "h3").len(),
        d.find(0, |d, n| d.attr(n, "role") == Some("heading") && d.attr(n, "aria-level") == Some("3")).len(),
        d.find(0, |d, n| d.tag(n) == "cite").len(),
        excluded.iter().filter(|x| **x).count(),
    );
    for a in d.find(root, is_title) {
        let url = clean_url(d.attr(a, "href").unwrap_or(""), page);
        let why = if excluded[a] {
            let by = d.ancestors(a).into_iter().find(|x| excluded[*x] && d.parent(*x).is_none_or(|p| !excluded[p]));
            by.map(|x| format!("excluded under <{} id={:?} class={:?}>", d.tag(x), d.attr(x, "id").unwrap_or(""), d.attr(x, "class").unwrap_or(""))).unwrap_or_else(|| "excluded".into())
        } else if !worth(&url) {
            "not a web page / Google's own".into()
        } else {
            "kept".into()
        };
        out.push_str(&format!("  title {:?} -> {} ({why})\n", clip(&d.text(a), 60), clip(&url, 80)));
    }
    let s = extract(html, page);
    out.push_str(&format!("serp: {} results, knowledge {}", s.results.len(), s.knowledge.is_some()));
    out
}

/// The results on a page, best first (`page`: its address, for relative links)
pub fn extract(html: &str, page: &str) -> Serp {
    let d = Doc::parse(html);
    let root = root_of(&d);
    let excluded = excluded_set(&d, root);
    let ok = |n: usize| !excluded[n];
    // 1 and 2: the title links
    let titles: Vec<usize> = d.find(root, is_title).into_iter().filter(|n| ok(*n)).collect();
    let mut out: Vec<Hit> = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for &a in &titles {
        let goto = clean_url(d.attr(a, "href").unwrap_or(""), page);
        if !worth(&goto) {
            continue;
        }
        let title = d.first(a, heading).map(|h| d.text(h)).filter(|t| !t.is_empty()).unwrap_or_else(|| d.text(a));
        if title.is_empty() {
            continue;
        }
        let block = block_of(&d, a, root, &titles);
        let cite_raw = d.first(block, |d, n| d.tag(n) == "cite").map(|c| d.text(c)).unwrap_or_default();
        // (the address: the page's own when it's there, else Google's /goto)
        let named = named_link(&d, block);
        let url = if !named.is_empty() && is_goto(&goto) { named.clone() } else { goto.clone() };
        let link = if !is_goto(&url) { url.clone() } else if !named.is_empty() { named } else { cite_link(&cite_raw) };
        let key = if link.is_empty() { key_of(&url) } else { key_of(&link) };
        if !seen.insert(key) {
            continue;
        }
        let host = Some(cite_host(&cite_raw)).filter(|h| !h.is_empty()).unwrap_or_else(|| if link.is_empty() { String::new() } else { crate::nav::host_of(&link) });
        let cite = Some(tidy_cite(&cite_raw)).filter(|c| !c.is_empty());
        out.push(Hit {
            title: clip(&title, 160),
            site: clip(&site_in(&d, block), 60),
            crumb: clip(&cite.unwrap_or_else(|| if link.is_empty() { host.clone() } else { crumb_of(&link) }), 90),
            snippet: clip(&snippet_in(&d, block, a), 320),
            icon: icon_in(&d, block),
            thumb: thumb_in(&d, block),
            media: in_media(&d, a),
            link,
            host: host.trim_start_matches("www.").to_string(),
            url,
        });
    }
    // 3: Google's markup changed past those: any link out of Google in a
    // top-level block of the results, one per block
    if out.len() < 2 {
        let list = d.by_id("rso").unwrap_or(root);
        for b in d.nodes[list].children.clone() {
            if !d.is_element(b) || !ok(b) {
                continue;
            }
            let link = d.first(b, |d, n| d.tag(n) == "a" && !excluded[n] && worth(&clean_url(d.attr(n, "href").unwrap_or(""), page)) && d.text(n).chars().count() >= 8);
            let Some(a) = link else { continue };
            let url = clean_url(d.attr(a, "href").unwrap_or(""), page);
            if !seen.insert(key_of(&url)) {
                continue;
            }
            let title = d.text(a);
            let link = if is_goto(&url) { String::new() } else { url.clone() };
            let host = crate::nav::host_of(&url).trim_start_matches("www.").to_string();
            out.push(Hit { title: clip(&title, 160), site: String::new(), crumb: clip(&crumb_of(&url), 90), snippet: clip(&snippet_in(&d, b, a), 320), icon: icon_in(&d, b), thumb: thumb_in(&d, b), media: false, link, host, url });
        }
    }
    // (pages first, a few; then the videos and posts; then the other pages)
    let (pages, media): (Vec<Hit>, Vec<Hit>) = out.into_iter().partition(|h| !h.media);
    let lead = pages.len().min(4);
    let mut out: Vec<Hit> = pages[..lead].to_vec();
    out.extend(media.into_iter().take(3));
    out.extend(pages[lead..].iter().cloned());
    out.truncate(MOST);
    let knowledge = knowledge(&d, page);
    let answer = answer_of(&d).or_else(|| knowledge.as_ref().and_then(|k| clean_answer(&k.description))).unwrap_or_default();
    Serp { results: out, knowledge, answer: clip(&answer, 300), chips: chips_of(&d, page) }
}

/// The query a results page is for (its q=)
pub fn query_of(page: &str) -> String {
    let q = page.split_once('?').map_or("", |(_, q)| q);
    let q = q.split('#').next().unwrap_or("");
    q.split('&').find_map(|p| p.strip_prefix("q=")).map(|v| collapse(&crate::nav::decode(&v.replace('+', " ")))).unwrap_or_default()
}

/// Google's own answer, the first there of: its featured snippet; its AI
/// Overview's first paragraph (only that, none of its labels); never
/// Google's AI Mode or any conversation ("You said …", "AI Mode replied
/// …": `chatty`). The knowledge panel's description comes after these
/// (`extract`), Search's own "Top results for …" line last
fn answer_of(d: &Doc) -> Option<String> {
    for n in d.find(0, |d, n| d.has_class(n, "hgKElc") || d.attr(n, "data-attrid").is_some_and(|a| a.starts_with("wa:/description"))) {
        if in_ai_mode(d, n) {
            continue;
        }
        if let Some(t) = clean_answer(&d.text(n)).filter(|t| t.chars().count() >= 30) {
            return Some(sentences(&t, 260));
        }
    }
    // (the AI Overview: its heading, then the first paragraph after it in
    // the block round both)
    let labels = d.find(0, |d, n| matches!(d.tag(n), "h1" | "h2" | "h3" | "div" | "span") && d.nodes[n].children.iter().all(|c| !d.is_element(*c) || d.tag(*c) == "span") && d.text(n) == "AI Overview");
    for label in labels {
        if in_ai_mode(d, label) {
            continue;
        }
        let mut c = label;
        let mut block = None;
        for _ in 0..8 {
            let Some(p) = d.parent(c) else { break };
            if d.text(p).chars().count() > 160 {
                block = Some(p);
                break;
            }
            c = p;
        }
        let Some(block) = block else { continue };
        if chatty(&d.text(block)) {
            continue;
        }
        if let Some(t) = first_paragraph(d, block, label) {
            return Some(sentences(&t, 260));
        }
    }
    None
}

/// Google's AI Mode (its widget, its conversation): never an answer
fn in_ai_mode(d: &Doc, n: usize) -> bool {
    std::iter::once(n).chain(d.ancestors(n)).any(|a| {
        d.attr(a, "aria-label").is_some_and(|l| l.contains("AI Mode") || l.contains("Conversation"))
            || d.attr(a, "data-attrid").is_some_and(|x| x.to_ascii_lowercase().contains("aimode"))
            || d.attr(a, "data-subtree").is_some_and(|x| x.contains("aimc"))
    })
}

/// A conversation's words, or AI Mode's
fn chatty(t: &str) -> bool {
    let l = t.to_lowercase();
    l.contains("you said") || l.contains(" replied") || l.starts_with("replied") || l.contains("ai mode")
}

/// Words that are the page's controls and notes, not the answer
const UI_WORDS: &[&str] = &["AI responses may include mistakes.", "AI responses may include mistakes", "Learn more", "Show more", "Show all", "Generating…", "Generating..."];

/// An answer's words without the page's labels; None when it's AI Mode's
/// or a conversation's, or nothing is left
fn clean_answer(t: &str) -> Option<String> {
    if chatty(t) {
        return None;
    }
    let mut t = collapse(t);
    for w in UI_WORDS {
        t = t.replace(w, " ");
    }
    let t = collapse(t.trim().trim_start_matches("AI Overview"));
    (!t.is_empty()).then_some(t)
}

/// A block's first paragraph after `label`: the first element (not the
/// label, not a control) with 60 characters or more of words that isn't
/// only a wrapper (a child with most of its words) and holds no block of
/// 60 or more (it is one paragraph, not several); cleaned
fn first_paragraph(d: &Doc, block: usize, label: usize) -> Option<String> {
    const BLOCKS: &[&str] = &["div", "p", "ul", "ol", "li", "section", "table", "h1", "h2", "h3", "h4"];
    let len = |n: usize| d.text(n).chars().count();
    let control = |n: usize| matches!(d.tag(n), "button" | "a" | "h1" | "h2" | "h3" | "h4") || d.attr(n, "role") == Some("button");
    for n in d.find(block, |_, _| true) {
        if d.within(n, label) || d.within(label, n) || control(n) || d.ancestors(n).iter().any(|a| control(*a)) {
            continue;
        }
        let l = len(n);
        if l < 60 {
            continue;
        }
        let wrapper = d.nodes[n].children.iter().any(|c| d.is_element(*c) && (len(*c) * 10 >= l * 8 || (BLOCKS.contains(&d.tag(*c)) && len(*c) >= 60)));
        if wrapper {
            continue;
        }
        if let Some(t) = clean_answer(&d.text(n)).filter(|t| t.chars().count() >= 40) {
            return Some(t);
        }
    }
    None
}

/// Whole sentences, at most about `n` characters
fn sentences(t: &str, n: usize) -> String {
    let t = collapse(t);
    if t.chars().count() <= n {
        return t;
    }
    let cut: String = t.chars().take(n).collect();
    match cut.rfind(". ") {
        Some(i) if i > n / 3 => cut[..=i].to_string(),
        _ => clip(&t, n),
    }
}

/// The page's related searches: its /search?q= links that aren't its own
/// query, its tabs or its pages ("Images", "Next")
fn chips_of(d: &Doc, page: &str) -> Vec<String> {
    let own = query_of(page).to_lowercase();
    let mut out: Vec<String> = Vec::new();
    for a in d.find(0, |d, n| d.tag(n) == "a") {
        let href = d.attr(a, "href").unwrap_or("");
        let u = clean_url(href, page);
        let path = u.split_once("://").and_then(|(_, r)| r.find('/').map(|i| &r[i..])).unwrap_or("");
        if !crate::quirk::wants_safari(&u) || !(path.starts_with("/search?") || path.starts_with("/search&")) {
            continue;
        }
        let params = path.split_once('?').map_or("", |(_, q)| q);
        if params.split('&').any(|p| ["tbm=", "udm=", "start=", "tbs=", "ibp=", "lns", "csui="].iter().any(|k| p.starts_with(k))) {
            continue;
        }
        if d.ancestors(a).iter().any(|x| matches!(d.tag(*x), "header" | "nav" | "form") || d.attr(*x, "role") == Some("navigation") || d.id_is(*x, "top_nav") || d.id_is(*x, "foot")) {
            continue;
        }
        let text = d.text(a);
        let q = query_of(&u);
        let t = if (2..=60).contains(&text.chars().count()) { text } else { q };
        let t = collapse(&t);
        if t.is_empty() || t.chars().count() > 60 || t.to_lowercase() == own || out.iter().any(|o| o.to_lowercase() == t.to_lowercase()) {
            continue;
        }
        out.push(t);
        if out.len() >= MOST_CHIPS {
            break;
        }
    }
    out
}

/// The knowledge panel, when its title and something more are there
fn knowledge(d: &Doc, page: &str) -> Option<Knowledge> {
    let attrid = |name: &str| d.first(0, |d, n| d.attr(n, "data-attrid") == Some(name));
    let title_n = attrid("title")?;
    let title = d.text(title_n);
    if title.is_empty() || title.chars().count() > 120 {
        return None;
    }
    let subtitle = attrid("subtitle").map(|n| d.text(n)).unwrap_or_default();
    let desc_n = attrid("description").or_else(|| d.first(0, |d, n| d.has_class(n, "kno-rdesc")));
    let (mut description, mut url) = (String::new(), String::new());
    if let Some(n) = desc_n {
        // (its words without the heading "Description" and the source's link)
        let link = d.first(n, |d, x| d.tag(x) == "a" && d.attr(x, "href").is_some());
        let words: Vec<String> = d.find(n, |d, x| d.tag(x) == "span" && link.is_none_or(|l| !d.within(x, l)) && d.first(x, |d, y| d.tag(y) == "span").is_none()).into_iter().map(|x| d.text(x)).filter(|t| t.chars().count() > 20).collect();
        description = words.into_iter().max_by_key(|t| t.chars().count()).unwrap_or_else(|| d.text(n));
        if let Some(l) = link {
            url = clean_url(d.attr(l, "href").unwrap_or(""), page);
        }
    }
    if url.is_empty() || !worth(&url) {
        url = attrid("visit_official_site").and_then(|n| d.first(n, |d, x| d.tag(x) == "a")).map(|a| clean_url(d.attr(a, "href").unwrap_or(""), page)).filter(|u| worth(u)).unwrap_or_default();
    }
    if subtitle.is_empty() && description.is_empty() {
        return None;
    }
    // (its picture: the panel's first, by its title)
    let panel = d.ancestors(title_n).into_iter().find(|a| d.id_is(*a, "rhs") || d.has_class(*a, "kp-wholepage") || d.has_class(*a, "kp-wholepage-osrp") || d.has_class(*a, "knowledge-panel")).unwrap_or(0);
    let image = d
        .find(panel, |d, n| d.tag(n) == "img" && (d.attr(n, "id").is_some_and(|i| i.starts_with("dimg_")) || d.ancestors(n).iter().any(|a| d.tag(*a) == "g-img" || d.attr(*a, "data-attrid") == Some("image"))))
        .into_iter()
        .find_map(|n| d.attr(n, "src").filter(|s| s.starts_with("data:image/") || s.starts_with("https://")).map(str::to_string))
        .unwrap_or_default();
    Some(Knowledge { title: clip(&title, 120), subtitle: clip(&subtitle, 120), description: clip(&description, 320), url, image })
}

/// At most `n` characters, an ellipsis when cut
fn clip(s: &str, n: usize) -> String {
    let s = collapse(s);
    if s.chars().count() <= n {
        return s;
    }
    let mut t: String = s.chars().take(n - 1).collect();
    t = t.trim_end().to_string();
    t.push('…');
    t
}

#[cfg(test)]
mod tests {
    use super::*;

    const PAGE: &str = "https://www.google.com/search?q=water+lily";

    fn titles(s: &Serp) -> Vec<&str> {
        s.results.iter().map(|h| h.title.as_str()).collect()
    }

    #[test]
    fn googles_page_its_results_in_order() {
        let s = extract(include_str!("fixtures/google-classic.html"), PAGE);
        assert_eq!(titles(&s), ["Nymphaea - Wikipedia", "Water lilies: how to grow them", "Water Lily | Flower Facts", "Hardy water lilies for ponds", "Water lily time-lapse"]);
        // (the video carousel: media, after the pages)
        assert!(s.results[4].media && !s.results[0].media);
        let w = &s.results[0];
        assert_eq!(w.url, "https://en.wikipedia.org/wiki/Nymphaea");
        assert_eq!(w.site, "Wikipedia");
        assert_eq!(w.crumb, "en.wikipedia.org › wiki › Nymphaea");
        assert!(w.snippet.starts_with("Nymphaea is a genus of hardy and tender aquatic plants"), "{}", w.snippet);
        assert!(w.icon.starts_with("data:image/png;base64,"));
        // (a /url?q= link unwrapped; a relative one made whole)
        assert_eq!(s.results[1].url, "https://www.rhs.org.uk/plants/water-lilies/growing-guide");
        assert_eq!(s.results[3].url, "https://ponds.example.com/hardy");
        // (no picture by it: none)
        assert_eq!(s.results[2].icon, "");
    }

    #[test]
    fn no_ads_no_people_also_ask() {
        let s = extract(include_str!("fixtures/google-classic.html"), PAGE);
        for h in &s.results {
            assert!(!h.url.contains("ads.example"), "an ad: {h:?}");
            assert!(!h.title.contains("lily pads?"), "people also ask: {h:?}");
            assert!(!h.url.contains("google.com/search"), "a related search: {h:?}");
        }
        // (the same page twice: once)
        assert_eq!(s.results.iter().filter(|h| h.url.contains("wikipedia")).count(), 1);
    }

    #[test]
    fn the_knowledge_panel() {
        let k = extract(include_str!("fixtures/google-classic.html"), PAGE).knowledge.expect("a knowledge panel");
        assert_eq!(k.title, "Water lily");
        assert_eq!(k.subtitle, "Genus of plants");
        assert!(k.description.starts_with("Nymphaea is a genus of hardy"), "{}", k.description);
        assert_eq!(k.url, "https://en.wikipedia.org/wiki/Nymphaea");
        assert!(k.image.starts_with("data:image/jpeg;base64,"));
    }

    #[test]
    fn newer_markup_without_the_old_classes() {
        // (no div.g, no VwiC3b: role=heading titles, line-clamped snippets,
        // a "Sponsored" label on an ad block)
        let s = extract(include_str!("fixtures/google-2026.html"), "https://www.google.co.in/search?q=rust+slint");
        assert_eq!(titles(&s), ["Slint | Declarative GUI for Rust", "slint - crates.io: Rust Package Registry", "Building a GUI in Rust with Slint"]);
        assert_eq!(s.results[0].snippet, "Slint is a declarative GUI toolkit to build native user interfaces for Rust, C++ and JavaScript apps.");
        assert_eq!(s.results[1].crumb, "crates.io › crates › slint");
        assert!(s.results.iter().all(|h| !h.url.contains("sponsor.example")));
        assert_eq!(s.knowledge, None);
    }

    #[test]
    fn markup_changed_past_every_class_still_gives_links() {
        // (no headings at all: the top-level blocks' outgoing links)
        let s = extract(include_str!("fixtures/google-unknown.html"), PAGE);
        assert_eq!(titles(&s), ["The first page, long enough", "A second page, long enough"]);
        assert_eq!(s.results[0].snippet, "A description of the first page that is long enough to count as one.");
    }

    #[test]
    fn another_engine_or_nothing_parsed() {
        assert!(extract("<html><body><p>No results</p></body></html>", PAGE).results.is_empty());
        assert!(extract("", PAGE).results.is_empty());
        assert!(extract("<div id=rso><a href=\"/search?q=more\"><h3>More results</h3></a></div>", PAGE).results.is_empty());
    }

    #[test]
    fn googles_real_page_28_nov() {
        // (reduced by hand from the user's own results page for "water lily":
        // /goto links only, the address in the cite line; short videos; a
        // product block; People also ask; People also search for)
        let s = extract(include_str!("fixtures/google-real-2026-11.html"), "https://www.google.com/search?q=water+lily&hl=en");
        let t = titles(&s);
        assert_eq!(t[..3], ["Nymphaeaceae", "Water lily | Description, Flower, Characteristics, & Facts", "How to grow waterlilies"]);
        let w = &s.results[0];
        assert!(w.url.starts_with("https://www.google.com/goto?url=") && w.url.contains("gsessionid="), "{}", w.url);
        assert_eq!(w.link, "https://en.wikipedia.org/wiki/Nymphaeaceae");
        assert_eq!(w.host, "en.wikipedia.org");
        assert_eq!(w.site, "Wikipedia");
        assert!(w.snippet.starts_with("Water lilies are rooted in soil"), "{}", w.snippet);
        assert!(w.icon.starts_with("data:image/png"));
        assert!(w.thumb.starts_with("data:image/jpeg"), "{}", w.thumb);
        assert!(!w.media);
        // (a cite cut short: no address of its own, the goto link and its host)
        let b = &s.results[1];
        assert_eq!((b.link.as_str(), b.host.as_str()), ("", "britannica.com"));
        // (a lazy picture's tiny gif is no picture)
        assert_eq!(b.thumb, "");
        // (the short videos: media, after the pages, with their stills)
        let m: Vec<&Hit> = s.results.iter().filter(|h| h.media).collect();
        assert_eq!(m.len(), 2);
        assert_eq!(m[0].title, "Want Water Lilies That Look Like This? in Aquascape Inc.");
        assert_eq!(m[0].site, "Instagram");
        assert!(m[0].thumb.starts_with("data:image/jpeg"));
        // (a video that names its address: that, not the goto link)
        assert_eq!(m[1].title, "Water lily Vs Lotus , What's the difference?");
        assert_eq!(m[1].link, "https://www.youtube.com/watch?v=Xyrda2jGqbw");
        assert_eq!(m[1].url, "https://www.youtube.com/watch?v=Xyrda2jGqbw");
        assert_eq!(m[1].site, "YouTube");
        // (no products, no People also ask)
        assert!(s.results.iter().all(|h| !h.title.contains("Water Lily Tuber") && !h.title.contains("Is water lily a lotus")));
        assert_eq!(s.results.len(), 5);
        // (the RHS page: its cite whole, so its address)
        assert_eq!(s.results[2].link, "https://www.rhs.org.uk/waterlilies/growing-guide");
        assert_eq!(s.chips, ["Water Lily near me", "Water lily vs lotus", "Water lily drawing", "Nelumbo nucifera"]);
        let k = s.knowledge.as_ref().unwrap();
        assert_eq!(k.title, "Water lilies");
        assert!(s.answer.starts_with("Nymphaeaceae is a family of flowering plants"), "{}", s.answer);
        assert_eq!(query_of("https://www.google.com/search?q=water+lily&hl=en"), "water lily");
    }

    #[test]
    fn answers_and_cites() {
        let d = Doc::parse(r#"<div><span class="hgKElc">Water lilies are aquatic plants in the family Nymphaeaceae. They grow in ponds. More words follow here.</span></div>"#);
        assert!(answer_of(&d).unwrap().starts_with("Water lilies are aquatic plants"));
        let d = Doc::parse(r#"<div><div><h2>AI Overview</h2><div>Water lilies (Nymphaea) are rooted aquatic plants with floating leaves and showy flowers that open by day. They need still water, full sun and rich soil to bloom well through the summer.</div></div></div>"#);
        assert!(answer_of(&d).unwrap().starts_with("Water lilies (Nymphaea) are rooted"));
        assert_eq!(answer_of(&Doc::parse("<p>nothing</p>")), None);
        // (Google's AI Mode, the user's page on 28 Nov: never the answer)
        let d = Doc::parse(r#"<div><div><h2>AI Overview</h2><div>AI Mode Conversation <span>You said: water lillies</span> <span>AI Mode replied: Water lilies (Nymphaea) are rooted aquatic plants with floating leaves and showy flowers.</span></div></div></div>"#);
        assert_eq!(answer_of(&d), None);
        let d = Doc::parse(r#"<div aria-label="AI Mode"><span class="hgKElc">Water lilies (Nymphaea) are rooted aquatic plants with floating leaves.</span></div>"#);
        assert_eq!(answer_of(&d), None);
        // (the AI Overview's first paragraph only, without its labels)
        let d = Doc::parse(r#"<div><div><div><span>AI Overview</span></div><div><div><div>Water lilies (Nymphaea) are rooted aquatic plants with <b>floating</b> leaves and showy flowers that open by day.</div><div>They need still water, full sun and rich soil to bloom well through the summer months.</div></div><div role="button">Show more</div><div>AI responses may include mistakes. Learn more</div></div></div></div>"#);
        assert_eq!(answer_of(&d).unwrap(), "Water lilies (Nymphaea) are rooted aquatic plants with floating leaves and showy flowers that open by day.");
        // (a featured snippet first, then the AI Overview)
        let d = Doc::parse(r#"<div><span class="hgKElc">The featured snippet says water lilies are aquatic plants.</span><div><h2>AI Overview</h2><div>Water lilies (Nymphaea) are rooted aquatic plants with floating leaves and showy flowers that open by day, all summer.</div></div></div>"#);
        assert!(answer_of(&d).unwrap().starts_with("The featured snippet"));
        assert_eq!(clean_answer("AI Overview Water lilies float. Show more"), Some("Water lilies float.".into()));
        assert_eq!(clean_answer("You said: hi"), None);
        assert_eq!(cite_link("https://www.rhs.org.uk › plants › waterlilies"), "https://www.rhs.org.uk/plants/waterlilies");
        assert_eq!(cite_link("https://www.britannica.com › ... › Food"), "");
        assert_eq!(cite_link("YouTube · The Channel"), "");
        assert_eq!(cite_host("https://www.britannica.com › ... › Food"), "www.britannica.com");
        assert_eq!(sentences("One two. Three four five six seven.", 12), "One two.");
    }

    #[test]
    fn what_it_made_of_a_page() {
        let e = explain(include_str!("fixtures/google-classic.html"), PAGE);
        assert!(e.contains("#rso found") && e.contains("serp: 5 results, knowledge true"), "{e}");
        assert!(e.contains("Do water lilies need lily pads?") && e.contains("excluded under"), "{e}");
    }

    #[test]
    fn addresses() {
        assert_eq!(clean_url("/url?q=https://a.example/x%3Fy%3D1&sa=U", PAGE), "https://a.example/x?y=1");
        assert_eq!(clean_url("https://www.google.com/url?sa=t&url=https%3A%2F%2Fb.example%2F", PAGE), "https://b.example/");
        assert_eq!(clean_url("//c.example/p", PAGE), "https://c.example/p");
        assert_eq!(clean_url("https://d.example/", PAGE), "https://d.example/");
        assert_eq!(crumb_of("https://www.example.com/a_b/c-d?x=1"), "example.com › a b › c d");
        assert_eq!(crumb_of("https://example.com/"), "example.com");
        assert_eq!(key_of("https://www.Example.com/a/#top"), key_of("http://example.com/a"));
        assert_eq!(clip("abcdef", 4), "abc…");
        assert_eq!(tidy_cite("https://www.rhs.org.uk  › plants"), "rhs.org.uk › plants");
    }
}
