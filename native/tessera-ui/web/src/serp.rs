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
//! Never an ad (Google's ad blocks, or a block labelled "Sponsored"/"Ad"),
//! "People also ask", related searches, carousels or the knowledge panel's
//! own links. The snippet: Google's snippet classes, else the longest run
//! of words in the block that isn't the title or the address. The favicon:
//! the small picture Google puts by the site's name (a data: URL here;
//! render.rs writes it out). A knowledge panel's title, subtitle, a short
//! description and its picture come too, only when the title and one of
//! the others are there (`data-attrid`, Google's names for them).

use crate::html::{collapse, Doc};

/// The most results read
pub const MOST: usize = 6;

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
}

/// The labels of blocks that aren't results (their heading's words)
const NOT_RESULTS: &[&str] = &[
    "people also ask",
    "related searches",
    "people also search for",
    "sponsored",
    "sponsored results",
    "ads",
    "ad",
    "top stories",
    "videos",
    "short videos",
    "images",
    "things to know",
    "what people are saying",
];

/// Google's own names for the parts that are never results
fn excluded_here(d: &Doc, n: usize) -> bool {
    const IDS: &[&str] = &["tads", "tadsb", "bottomads", "taw", "rhs", "botstuff", "brs", "extrares", "appbar", "top_nav", "searchform"];
    const CLASSES: &[&str] = &["related-question-pair", "uEierd", "commercial-unit-desktop-top", "commercial-unit-desktop-rhs", "cu-container", "pla-unit", "kp-wholepage", "kno-kp", "kp-blk", "xpdopen", "cbphWd", "wQiwMc"];
    const JSNAMES: &[&str] = &["yEVEwb", "Cpkphb", "N760b"];
    const TAGS: &[&str] = &["g-scrolling-carousel", "g-section-with-header", "g-more-link", "g-accordion-expander", "inline-video", "g-inner-card", "header", "footer", "nav", "form"];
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
    let small = |n: usize| {
        let dim = |k: &str| d.attr(n, k).and_then(|v| v.trim_end_matches("px").parse::<u32>().ok());
        matches!((dim("width"), dim("height")), (Some(w), Some(h)) if w <= 32 && h <= 32)
    };
    let imgs = d.find(block, |d, n| d.tag(n) == "img");
    let pick = imgs.iter().find(|n| d.has_class(**n, "XNo5Ab")).or_else(|| imgs.iter().find(|n| small(**n)));
    pick.and_then(|n| src(*n)).unwrap_or_default()
}

fn site_in(d: &Doc, block: usize) -> String {
    d.first(block, |d, n| d.has_class(n, "VuuXrf")).map(|n| d.text(n)).unwrap_or_default()
}

/// Where the results are: the results' column (or the whole page)
fn root_of(d: &Doc) -> usize {
    ["rso", "search", "center_col", "rcnt", "main"].iter().find_map(|id| d.by_id(id)).unwrap_or(0)
}

/// A result's address that's worth a row: a web page, not Google's own search
fn worth(url: &str) -> bool {
    crate::nav::is_http(url) && !crate::quirk::wants_safari(url)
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
        let url = clean_url(d.attr(a, "href").unwrap_or(""), page);
        if !worth(&url) || !seen.insert(key_of(&url)) {
            continue;
        }
        let title = d.first(a, heading).map(|h| d.text(h)).filter(|t| !t.is_empty()).unwrap_or_else(|| d.text(a));
        if title.is_empty() {
            continue;
        }
        let block = block_of(&d, a, root, &titles);
        let cite = d.first(block, |d, n| d.tag(n) == "cite").map(|c| tidy_cite(&d.text(c))).filter(|c| !c.is_empty());
        out.push(Hit {
            title: clip(&title, 160),
            site: clip(&site_in(&d, block), 60),
            crumb: clip(&cite.unwrap_or_else(|| crumb_of(&url)), 90),
            snippet: clip(&snippet_in(&d, block, a), 320),
            icon: icon_in(&d, block),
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
            out.push(Hit { title: clip(&title, 160), site: String::new(), crumb: clip(&crumb_of(&url), 90), snippet: clip(&snippet_in(&d, b, a), 320), icon: icon_in(&d, b), url });
        }
    }
    out.truncate(MOST);
    Serp { results: out, knowledge: knowledge(&d, page) }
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
        assert_eq!(titles(&s), ["Nymphaea - Wikipedia", "Water lilies: how to grow them", "Water Lily | Flower Facts", "Hardy water lilies for ponds"]);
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
    fn no_ads_no_people_also_ask_no_carousels() {
        let s = extract(include_str!("fixtures/google-classic.html"), PAGE);
        for h in &s.results {
            assert!(!h.url.contains("ads.example"), "an ad: {h:?}");
            assert!(!h.title.contains("lily pads?"), "people also ask: {h:?}");
            assert!(!h.url.contains("video.example"), "a carousel: {h:?}");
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
    fn what_it_made_of_a_page() {
        let e = explain(include_str!("fixtures/google-classic.html"), PAGE);
        assert!(e.contains("#rso found") && e.contains("serp: 4 results, knowledge true"), "{e}");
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
