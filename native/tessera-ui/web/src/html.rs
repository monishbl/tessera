//! A small, forgiving HTML reader: enough to read a results page's markup
//! (serp.rs) as a tree, without a browser. The markup it gets is a page's
//! own DOM serialized by WebKit (outerHTML: well formed, every element
//! closed), or a test's hand-made fixture; anything odd is taken in
//! without failing (an end tag with no start is dropped, an element left
//! open is closed at the end). Scripts', styles' and templates' insides
//! are skipped; the common character references are decoded.

/// One node: an element (its tag lower case) or text (`tag` empty)
#[derive(Clone, Debug, Default)]
pub struct Node {
    pub tag: String,
    pub attrs: Vec<(String, String)>,
    pub text: String,
    pub parent: Option<usize>,
    pub children: Vec<usize>,
}

/// The tree: node 0 is the document itself
#[derive(Clone, Debug)]
pub struct Doc {
    pub nodes: Vec<Node>,
}

/// Elements that never have an end tag
const VOID: &[&str] = &["area", "base", "br", "col", "embed", "hr", "img", "input", "link", "meta", "param", "source", "track", "wbr"];
/// Elements whose insides are raw text (skipped: nothing in them is read)
const RAW: &[&str] = &["script", "style", "template", "noscript", "textarea", "title", "iframe", "svg"];
/// Elements that break text into its own run (inner_text puts a space round them)
const BLOCK: &[&str] = &["address", "article", "aside", "blockquote", "br", "dd", "div", "dl", "dt", "figcaption", "figure", "footer", "form", "h1", "h2", "h3", "h4", "h5", "h6", "header", "hr", "li", "main", "nav", "ol", "p", "pre", "section", "table", "td", "th", "tr", "ul"];

/// A character reference's text (`name` without & and ;), None: not one known
fn entity(name: &str) -> Option<String> {
    if let Some(n) = name.strip_prefix('#') {
        let v = if let Some(h) = n.strip_prefix('x').or_else(|| n.strip_prefix('X')) { u32::from_str_radix(h, 16).ok()? } else { n.parse::<u32>().ok()? };
        return char::from_u32(v).filter(|c| *c != '\0').map(|c| c.to_string());
    }
    let c = match name {
        "amp" => '&',
        "lt" => '<',
        "gt" => '>',
        "quot" => '"',
        "apos" => '\'',
        "nbsp" => '\u{a0}',
        "middot" => '·',
        "rsaquo" => '›',
        "lsaquo" => '‹',
        "raquo" => '»',
        "laquo" => '«',
        "hellip" => '…',
        "mdash" => '—',
        "ndash" => '–',
        "bull" => '•',
        "copy" => '©',
        "reg" => '®',
        "trade" => '™',
        "rsquo" => '\u{2019}',
        "lsquo" => '\u{2018}',
        "rdquo" => '\u{201d}',
        "ldquo" => '\u{201c}',
        "times" => '×',
        "deg" => '°',
        _ => return None,
    };
    Some(c.to_string())
}

/// Text with its character references decoded
pub fn decode(s: &str) -> String {
    if !s.contains('&') {
        return s.to_string();
    }
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(i) = rest.find('&') {
        out.push_str(&rest[..i]);
        let after = &rest[i + 1..];
        let end = after.char_indices().take(12).find(|(_, c)| *c == ';').map(|(j, _)| j);
        match end.and_then(|j| entity(&after[..j]).map(|t| (j, t))) {
            Some((j, t)) => {
                out.push_str(&t);
                rest = &after[j + 1..];
            }
            None => {
                out.push('&');
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out
}

/// `s` from byte `i`, lower case ASCII compared with `pat`
fn starts_ci(s: &[u8], i: usize, pat: &str) -> bool {
    s.len() >= i + pat.len() && s[i..i + pat.len()].eq_ignore_ascii_case(pat.as_bytes())
}

fn name_char(b: u8) -> bool {
    !(b.is_ascii_whitespace() || b == b'>' || b == b'/' || b == b'=' || b == b'<')
}

/// Reads a start tag's attributes from `i` (just after its name); returns
/// them, where the tag ends (after `>`), and whether it closed itself (`/>`)
fn attrs(src: &str, mut i: usize) -> (Vec<(String, String)>, usize, bool) {
    let s = src.as_bytes();
    let mut out = Vec::new();
    let mut selfclose = false;
    loop {
        while i < s.len() && s[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= s.len() {
            return (out, i, selfclose);
        }
        match s[i] {
            b'>' => return (out, i + 1, selfclose),
            b'/' => {
                selfclose = true;
                i += 1;
                continue;
            }
            _ => {}
        }
        selfclose = false;
        let start = i;
        while i < s.len() && name_char(s[i]) {
            i += 1;
        }
        if i == start {
            // (a stray character: passed over)
            i += 1;
            continue;
        }
        let name = src[start..i].to_ascii_lowercase();
        while i < s.len() && s[i].is_ascii_whitespace() {
            i += 1;
        }
        let mut value = String::new();
        if i < s.len() && s[i] == b'=' {
            i += 1;
            while i < s.len() && s[i].is_ascii_whitespace() {
                i += 1;
            }
            if i < s.len() && (s[i] == b'"' || s[i] == b'\'') {
                let q = s[i];
                let vs = i + 1;
                let ve = s[vs..].iter().position(|b| *b == q).map_or(s.len(), |p| vs + p);
                value = decode(&src[vs..ve]);
                i = (ve + 1).min(s.len());
            } else {
                let vs = i;
                while i < s.len() && !s[i].is_ascii_whitespace() && s[i] != b'>' {
                    i += 1;
                }
                value = decode(&src[vs..i]);
            }
        }
        out.push((name, value));
    }
}

impl Doc {
    /// Reads markup into a tree (never fails)
    pub fn parse(src: &str) -> Doc {
        let mut nodes = vec![Node { tag: "#document".into(), ..Default::default() }];
        let mut open: Vec<usize> = vec![0];
        let s = src.as_bytes();
        let mut i = 0;
        let mut text_from = 0;
        let push = |nodes: &mut Vec<Node>, open: &[usize], n: Node| -> usize {
            let id = nodes.len();
            let parent = *open.last().unwrap_or(&0);
            nodes.push(Node { parent: Some(parent), ..n });
            nodes[parent].children.push(id);
            id
        };
        let flush = |nodes: &mut Vec<Node>, open: &[usize], from: usize, to: usize| {
            if to > from {
                let t = &src[from..to];
                if !t.is_empty() {
                    push(nodes, open, Node { text: decode(t), ..Default::default() });
                }
            }
        };
        while i < s.len() {
            if s[i] != b'<' {
                i += 1;
                continue;
            }
            // A comment, a doctype or a processing instruction: skipped
            if starts_ci(s, i, "<!--") {
                flush(&mut nodes, &open, text_from, i);
                let end = src[i + 4..].find("-->").map_or(s.len(), |p| i + 4 + p + 3);
                i = end;
                text_from = i;
                continue;
            }
            if i + 1 < s.len() && (s[i + 1] == b'!' || s[i + 1] == b'?') {
                flush(&mut nodes, &open, text_from, i);
                i = src[i..].find('>').map_or(s.len(), |p| i + p + 1);
                text_from = i;
                continue;
            }
            // An end tag
            if i + 1 < s.len() && s[i + 1] == b'/' {
                let ns = i + 2;
                let mut ne = ns;
                while ne < s.len() && name_char(s[ne]) {
                    ne += 1;
                }
                if ne == ns {
                    i += 1;
                    continue;
                }
                flush(&mut nodes, &open, text_from, i);
                let name = src[ns..ne].to_ascii_lowercase();
                // (pops to the element it closes; one that isn't open is dropped)
                if let Some(pos) = open.iter().rposition(|n| nodes[*n].tag == name) {
                    if pos > 0 {
                        open.truncate(pos);
                    }
                }
                i = src[ne..].find('>').map_or(s.len(), |p| ne + p + 1);
                text_from = i;
                continue;
            }
            // A start tag
            let ns = i + 1;
            if ns >= s.len() || !s[ns].is_ascii_alphabetic() {
                i += 1;
                continue;
            }
            let mut ne = ns;
            while ne < s.len() && name_char(s[ne]) {
                ne += 1;
            }
            flush(&mut nodes, &open, text_from, i);
            let tag = src[ns..ne].to_ascii_lowercase();
            let (a, after, selfclose) = attrs(src, ne);
            i = after;
            text_from = i;
            if RAW.contains(&tag.as_str()) {
                // (its insides skipped, to its end tag)
                let close = format!("</{tag}");
                let mut j = i;
                let end = loop {
                    match src[j..].find("</") {
                        Some(p) if starts_ci(s, j + p, &close) => break j + p,
                        Some(p) => j = j + p + 2,
                        None => break s.len(),
                    }
                };
                push(&mut nodes, &open, Node { tag, attrs: a, ..Default::default() });
                i = src[end..].find('>').map_or(s.len(), |p| end + p + 1);
                text_from = i;
                continue;
            }
            let id = push(&mut nodes, &open, Node { tag: tag.clone(), attrs: a, ..Default::default() });
            if !selfclose && !VOID.contains(&tag.as_str()) {
                open.push(id);
            }
        }
        flush(&mut nodes, &open, text_from, s.len());
        Doc { nodes }
    }

    pub fn tag(&self, n: usize) -> &str {
        &self.nodes[n].tag
    }

    pub fn is_element(&self, n: usize) -> bool {
        !self.nodes[n].tag.is_empty() && n != 0
    }

    pub fn attr(&self, n: usize, name: &str) -> Option<&str> {
        self.nodes[n].attrs.iter().find(|(k, _)| k == name).map(|(_, v)| v.as_str())
    }

    pub fn has_class(&self, n: usize, class: &str) -> bool {
        self.attr(n, "class").is_some_and(|c| c.split_ascii_whitespace().any(|x| x == class))
    }

    pub fn id_is(&self, n: usize, id: &str) -> bool {
        self.attr(n, "id") == Some(id)
    }

    pub fn parent(&self, n: usize) -> Option<usize> {
        self.nodes[n].parent
    }

    /// Every node under `n` (not `n`), in document order
    pub fn descendants(&self, n: usize) -> Vec<usize> {
        let mut out = Vec::new();
        let mut stack: Vec<usize> = self.nodes[n].children.iter().rev().copied().collect();
        while let Some(x) = stack.pop() {
            out.push(x);
            stack.extend(self.nodes[x].children.iter().rev().copied());
        }
        out
    }

    /// The elements under `n` that `f` says yes to, in document order
    pub fn find(&self, n: usize, f: impl Fn(&Doc, usize) -> bool) -> Vec<usize> {
        self.descendants(n).into_iter().filter(|x| self.is_element(*x) && f(self, *x)).collect()
    }

    /// The first element under `n` that `f` says yes to
    pub fn first(&self, n: usize, f: impl Fn(&Doc, usize) -> bool) -> Option<usize> {
        self.find(n, f).into_iter().next()
    }

    /// The element with this id
    pub fn by_id(&self, id: &str) -> Option<usize> {
        (1..self.nodes.len()).find(|n| self.id_is(*n, id))
    }

    /// Whether `a` is `n` or one of its ancestors
    pub fn within(&self, n: usize, a: usize) -> bool {
        let mut c = Some(n);
        while let Some(x) = c {
            if x == a {
                return true;
            }
            c = self.nodes[x].parent;
        }
        false
    }

    /// `n`'s ancestors, nearest first (not `n`)
    pub fn ancestors(&self, n: usize) -> Vec<usize> {
        let mut out = Vec::new();
        let mut c = self.nodes[n].parent;
        while let Some(x) = c {
            if x == 0 {
                break;
            }
            out.push(x);
            c = self.nodes[x].parent;
        }
        out
    }

    /// Hidden by its own style or attribute (display:none, hidden, aria-hidden)
    pub fn hidden(&self, n: usize) -> bool {
        if self.attr(n, "hidden").is_some() || self.attr(n, "aria-hidden") == Some("true") {
            return true;
        }
        self.attr(n, "style").is_some_and(|s| {
            let s: String = s.chars().filter(|c| !c.is_whitespace()).collect::<String>().to_ascii_lowercase();
            s.contains("display:none") || s.contains("visibility:hidden")
        })
    }

    /// The words under `n` as they read: runs joined, blocks apart, spaces
    /// collapsed (hidden parts left out)
    pub fn text(&self, n: usize) -> String {
        let mut out = String::new();
        self.text_into(n, &mut out);
        collapse(&out)
    }

    fn text_into(&self, n: usize, out: &mut String) {
        let node = &self.nodes[n];
        if node.tag.is_empty() {
            out.push_str(&node.text);
            return;
        }
        if n != 0 && self.hidden(n) {
            return;
        }
        let block = BLOCK.contains(&node.tag.as_str());
        if block {
            out.push(' ');
        }
        for c in &node.children {
            self.text_into(*c, out);
        }
        if block {
            out.push(' ');
        }
    }
}

/// Spaces (and no-break spaces, new lines) collapsed to one, trimmed
pub fn collapse(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut space = false;
    for c in s.chars() {
        if c.is_whitespace() || c == '\u{a0}' || c == '\u{200b}' {
            space = !out.is_empty();
        } else {
            if space {
                out.push(' ');
                space = false;
            }
            out.push(c);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_tree_from_markup() {
        let d = Doc::parse(r#"<!doctype html><div id="a" class="x  y"><a href="/url?q=1&amp;b=2">One <b>two</b></a><br><img src=x.png alt='p'><p>three</p></div>"#);
        let a = d.by_id("a").unwrap();
        assert!(d.has_class(a, "x") && d.has_class(a, "y") && !d.has_class(a, "z"));
        let link = d.first(a, |d, n| d.tag(n) == "a").unwrap();
        assert_eq!(d.attr(link, "href"), Some("/url?q=1&b=2"));
        assert_eq!(d.text(link), "One two");
        let img = d.first(a, |d, n| d.tag(n) == "img").unwrap();
        assert_eq!(d.attr(img, "src"), Some("x.png"));
        // (the img is void: the p is its sibling, not its child)
        assert_eq!(d.parent(img), Some(a));
        assert_eq!(d.text(a), "One two three");
        assert!(d.within(img, a) && !d.within(a, img));
    }

    #[test]
    fn scripts_comments_and_hidden_parts_are_left_out() {
        let d = Doc::parse("<div>a<script>var x = '</div>';</script><!-- <b>no</b> --><style>.q{}</style><span style=\"display: none\">hid</span><span aria-hidden=\"true\">den</span>b</div>");
        assert_eq!(d.text(0), "ab");
    }

    #[test]
    fn odd_markup_is_taken_in() {
        // (a stray end tag dropped; an element left open closed at the end)
        let d = Doc::parse("<div><span>x</p></span><em>y");
        assert_eq!(d.text(0), "xy");
        let d = Doc::parse("a < b and <3 & c &bogus; &#8250; &#x203A; &rsaquo;");
        assert_eq!(d.text(0), "a < b and <3 & c &bogus; › › ›");
        assert_eq!(Doc::parse("").nodes.len(), 1);
        assert_eq!(Doc::parse("<").text(0), "<");
        assert_eq!(collapse("  a \n\u{a0} b  "), "a b");
    }
}
