//! Search's rows from your own files (24 Dec): documents by their names and
//! what's in them, screenshots by their words, what you copied. The index is
//! this computer's own (tessera_core::search_index); a helper answers from
//! it while Search is open (file-index.py serve), off the UI thread, and
//! ends with it. What's typed goes to that helper and nowhere else, and
//! these rows' words never go to the AI ("Ask AI" sends the question alone).
//!
//! Enter opens a file, previews a screenshot with the words marked, pastes a
//! copied text. Shift+Space or Ctrl+Y previews, with the words marked;
//! Ctrl+Enter shows the file in its folder; Ctrl+Shift+C copies its text.

use serde_json::Value;
use std::io::{BufRead, BufReader, Write};
use std::process::{Child, ChildStdin, Command, Stdio};
use tessera_core::rank::{self, Row, Run};

/// Row.kind of these rows
pub const FILE: &str = "index-file";
pub const SHOT: &str = "index-shot";
pub const CLIP: &str = "index-clip";

/// One of the helper's answers
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Hit {
    /// file | shot | clip
    pub src: String,
    pub path: String,
    pub name: String,
    /// when it was changed or copied (unix seconds, 0 not known)
    pub time: i64,
    /// the words where they were found, and which letters of it they are
    pub text: String,
    pub marks: Vec<(usize, usize)>,
    /// a clipboard entry's number, or a pin's whole text
    pub id: String,
    pub copy: String,
}

impl Hit {
    /// The words found, once each (what the preview marks)
    pub fn words(&self) -> String {
        let c: Vec<char> = self.text.chars().collect();
        let mut out: Vec<String> = Vec::new();
        for &(a, b) in &self.marks {
            let w: String = c.get(a..b).unwrap_or(&[]).iter().collect::<String>().to_lowercase();
            if !w.is_empty() && !out.contains(&w) {
                out.push(w);
            }
        }
        out.join(" ")
    }
}

/// The question for what's typed: from 3 letters, not in Search's own modes
/// (AI, commands, emoji, the clipboard's list); "/" asks for files
pub fn question(text: &str) -> Option<String> {
    let t = text.trim();
    if t.starts_with(['?', '>', ':', ';']) {
        return None;
    }
    let t = t.trim_start_matches('/').trim();
    (t.chars().count() >= 3).then(|| t.to_string())
}

/// A line of the helper's: the question's number and its hits
pub fn parse(line: &str) -> Option<(u64, Vec<Hit>)> {
    let v: Value = serde_json::from_str(line).ok()?;
    let s = |h: &Value, k: &str| h[k].as_str().unwrap_or("").to_string();
    let hits = v["hits"]
        .as_array()?
        .iter()
        .map(|h| Hit {
            src: s(h, "src"),
            path: s(h, "path"),
            name: s(h, "name"),
            time: h["time"].as_i64().unwrap_or(0),
            text: s(h, "text"),
            marks: h["marks"].as_array().map(|m| m.iter().filter_map(|p| Some((p[0].as_u64()? as usize, p[1].as_u64()? as usize))).collect()).unwrap_or_default(),
            id: s(h, "id"),
            copy: s(h, "copy"),
        })
        .collect();
    Some((v["id"].as_u64()?, hits))
}

/// file-index.py serve, from when Search opens until it closes
#[derive(Default)]
pub struct Finder {
    child: Option<(Child, ChildStdin)>,
    /// the newest question's number (never one used before: an answer of
    /// the last opening's isn't this one's)
    pub id: u64,
}

impl Finder {
    pub fn start(&mut self, got: impl Fn(u64, Vec<Hit>) + Send + 'static) {
        self.stop();
        let Some(script) = tessera_core::search_index::script() else { return };
        let Ok(mut c) = Command::new("python3").arg("-I").arg(script).arg("serve").stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn() else { return };
        let (Some(stdin), Some(stdout)) = (c.stdin.take(), c.stdout.take()) else { return };
        std::thread::spawn(move || {
            for line in BufReader::new(stdout).lines().map_while(Result::ok) {
                if let Some((id, hits)) = parse(&line) {
                    got(id, hits);
                }
            }
        });
        self.child = Some((c, stdin));
        self.write(&tessera_core::search_index::serve_setup());
    }

    fn write(&mut self, v: &Value) {
        let line = v.to_string() + "\n";
        if self.child.as_mut().is_some_and(|(_, i)| i.write_all(line.as_bytes()).and_then(|_| i.flush()).is_err()) {
            self.stop();
        }
    }

    pub fn ask(&mut self, q: &str) {
        self.id += 1;
        self.write(&serde_json::json!({"id": self.id, "q": q}));
    }

    pub fn stop(&mut self) {
        self.id += 1;
        if let Some((mut c, stdin)) = self.child.take() {
            drop(stdin);
            let _ = c.kill();
            let _ = c.wait();
        }
    }
}

impl Drop for Finder {
    fn drop(&mut self) {
        self.stop();
    }
}

/// The hits as rows. `when` writes a time (unix seconds)
pub fn rows(hits: &[Hit], home: &str, when: impl Fn(i64) -> String) -> Vec<Row> {
    hits.iter()
        .filter_map(|h| {
            let folder = h.path.rsplit_once('/').map_or("", |x| x.0);
            Some(match h.src.as_str() {
                "file" => Row {
                    section: "Files".into(),
                    title: h.name.clone(),
                    // (where it is in a word, then what it says there)
                    subtitle: if h.text.is_empty() { rank::home_short(folder, home) } else { format!("{} · {}", folder.rsplit('/').next().unwrap_or(""), h.text) },
                    icon: rank::icon_for_file(&h.path).into(),
                    icon_fallback: "text-x-generic",
                    path: h.path.clone(),
                    kind: FILE.into(),
                    run: Run::File(h.path.clone()),
                    ..Default::default()
                },
                "shot" => Row {
                    section: "Screenshots".into(),
                    title: if h.text.is_empty() { h.name.clone() } else { h.text.clone() },
                    subtitle: when(h.time),
                    glyph: "image".into(),
                    picture: h.path.clone(),
                    path: h.path.clone(),
                    kind: SHOT.into(),
                    run: Run::Preview(h.path.clone(), h.words()),
                    ..Default::default()
                },
                "clip" if !h.id.is_empty() || !h.copy.is_empty() => Row {
                    section: "Clipboard".into(),
                    title: h.text.clone(),
                    subtitle: if h.id.is_empty() { "Pinned".into() } else if h.time > 0 { format!("Copied {}", when(h.time)) } else { String::new() },
                    glyph: "clipboard-text".into(),
                    kind: CLIP.into(),
                    run: Run::Paste(h.id.clone(), h.copy.clone()),
                    ..Default::default()
                },
                _ => return None,
            })
        })
        .collect()
}

/// The ranking's rows with these: after your apps and actions, before asking
/// AI and the web, a file or screenshot never twice. In "/" (files alone)
/// what's inside files joins the names found there.
pub fn merge(text: &str, mine: &[Row], rows: &mut Vec<Row>) {
    if mine.is_empty() || question(text).is_none() {
        return;
    }
    if text.trim_start().starts_with('/') {
        let mut found: Vec<Row> = Vec::new();
        for r in mine.iter().filter(|r| r.kind != CLIP) {
            match rows.iter_mut().find(|x| x.section == "Files" && x.path == r.path) {
                Some(x) => {
                    x.kind = r.kind.clone();
                    if r.kind == FILE {
                        x.subtitle = r.subtitle.clone();
                    }
                }
                None => found.push(Row { section: "File contents".into(), ..r.clone() }),
            }
        }
        rows.retain(|x| x.section != "File contents" || !found.iter().any(|r| r.path == x.path));
        let at = rows.iter().position(|r| r.section == "File contents").unwrap_or(rows.len());
        rows.splice(at..at, found);
        return;
    }
    // (the shell's own screenshot rows: the ones the index hasn't yet, under
    // the same heading; a note found by its name is its row there)
    let shown: Vec<String> = rows.iter().filter(|r| r.section != "Screenshots" && !r.path.is_empty()).map(|r| r.path.clone()).collect();
    let mut add: Vec<Row> = mine.iter().filter(|r| r.path.is_empty() || !shown.contains(&r.path)).cloned().collect();
    let (theirs, rest): (Vec<Row>, Vec<Row>) = std::mem::take(rows).into_iter().partition(|r| r.section == "Screenshots");
    *rows = rest;
    let theirs: Vec<Row> = theirs.into_iter().filter(|r| !add.iter().any(|m| m.path == r.path)).collect();
    let at = add.iter().rposition(|r| r.section == "Screenshots").or_else(|| add.iter().rposition(|r| r.section == "Files")).map_or(0, |i| i + 1);
    add.splice(at..at, theirs);
    // (what's yours goes before apps to install, and the "Looking for apps…"
    // line is no answer once something here is: it was the one picked, and
    // Enter opened the App Store)
    let mut store: Vec<Row> = Vec::new();
    if !add.is_empty() {
        let (s, rest): (Vec<Row>, Vec<Row>) = std::mem::take(rows).into_iter().partition(|r| r.section == "Software");
        *rows = rest;
        store = s.into_iter().filter(|r| !r.loading).collect();
    }
    add.append(&mut store);
    let at = rows.iter().position(|r| r.section == "Ask AI" || r.section == "Web").unwrap_or(rows.len());
    rows.splice(at..at, add);
}

#[cfg(test)]
mod tests {
    use super::*;

    const LINE: &str = r#"{"id": 7, "hits": [
        {"src": "file", "path": "/home/u/Documents/letter.txt", "name": "letter.txt", "kind": "text", "time": 5, "text": "…the café invoice for March…", "marks": [[10, 17], [22, 27]], "score": 1},
        {"src": "file", "path": "/home/u/Documents/work/Invoice.pdf", "name": "Invoice.pdf", "time": 5, "text": "", "marks": []},
        {"src": "shot", "path": "/home/u/Pictures/Screenshots/1.png", "name": "1.png", "time": 6, "text": "Invoice total", "marks": [[0, 7]]},
        {"src": "clip", "id": "12", "time": 7, "text": "invoice 4", "marks": [[0, 7]]},
        {"src": "clip", "copy": "pinned\ninvoice", "time": 0, "text": "pinned invoice", "marks": []},
        {"src": "clip", "time": 0, "text": "nothing to paste"}]}"#;

    #[test]
    fn yours_come_before_apps_to_install() {
        let r = |section: &str, loading: bool| Row { section: section.into(), title: section.into(), loading, ..Default::default() };
        let mut rows = vec![r("Software", true), r("Ask AI", false), r("Web", false)];
        let hits = mine();
        merge("invoice", &hits, &mut rows);
        assert_eq!(rows[0].section, "Files");
        assert!(rows.iter().all(|x| x.section != "Software"));
        let mut rows = vec![r("Software", false), r("Ask AI", false)];
        merge("invoice", &hits, &mut rows);
        let at = |s: &str| rows.iter().position(|x| x.section == s).unwrap();
        assert!(at("Files") < at("Software") && at("Software") < at("Ask AI"));
        // nothing of yours: as it was
        let mut rows = vec![r("Software", true), r("Ask AI", false)];
        merge("invoice", &[], &mut rows);
        assert_eq!(rows[0].section, "Software");
    }

    fn mine() -> Vec<Row> {
        let (id, hits) = parse(&LINE.replace('\n', "")).unwrap();
        assert_eq!((id, hits.len()), (7, 6));
        assert_eq!(hits[0].words(), "invoice march");
        rows(&hits, "/home/u", |t| format!("t{t}"))
    }

    fn row(section: &str, path: &str) -> Row {
        Row { section: section.into(), title: section.into(), path: path.into(), ..Default::default() }
    }

    fn sections(r: &[Row]) -> Vec<&str> {
        r.iter().map(|r| r.section.as_str()).collect()
    }

    #[test]
    fn what_is_asked() {
        assert_eq!(question(" pdf last week ").as_deref(), Some("pdf last week"));
        assert_eq!(question("/ invoice").as_deref(), Some("invoice"));
        for q in ["", "in", "/in", "?why not", "> ls -la", ":smile", ";copied"] {
            assert_eq!(question(q), None, "{q}");
        }
    }

    #[test]
    fn hits_as_rows() {
        let r = mine();
        assert_eq!(sections(&r), ["Files", "Files", "Screenshots", "Clipboard", "Clipboard"]);
        assert_eq!((r[0].title.as_str(), r[0].subtitle.as_str()), ("letter.txt", "Documents · …the café invoice for March…"));
        assert_eq!((r[1].subtitle.as_str(), r[1].icon.as_str()), ("~/Documents/work", "application-pdf"));
        assert_eq!((r[2].title.as_str(), r[2].subtitle.as_str(), &r[2].run), ("Invoice total", "t6", &Run::Preview("/home/u/Pictures/Screenshots/1.png".into(), "invoice".into())));
        assert_eq!((r[3].subtitle.as_str(), &r[3].run), ("Copied t7", &Run::Paste("12".into(), String::new())));
        assert_eq!((r[4].subtitle.as_str(), &r[4].run), ("Pinned", &Run::Paste(String::new(), "pinned\ninvoice".into())));
        assert_eq!(parse("nonsense"), None);
        assert_eq!(parse("{\"id\": 1}"), None);
    }

    #[test]
    fn their_place_among_the_rest() {
        let shot = "/home/u/Pictures/Screenshots/1.png";
        let mut r = vec![row("Top Hit", ""), row("Ask AI", ""), row("Web", ""), row("Notes", "/home/u/Documents/letter.txt"), row("Screenshots", shot), row("Screenshots", "/s/2.png")];
        merge("invoice", &mine(), &mut r);
        // (the note's own row stays the one; the same screenshot once)
        assert_eq!(sections(&r), ["Top Hit", "Files", "Screenshots", "Screenshots", "Clipboard", "Clipboard", "Ask AI", "Web", "Notes"]);
        assert_eq!((r[2].kind.as_str(), r[3].path.as_str()), (SHOT, "/s/2.png"));
        // nothing found, or another mode: as it was
        let mut r = vec![row("Web", "")];
        merge("invoice", &[], &mut r);
        merge("? invoice", &mine(), &mut r);
        assert_eq!(r.len(), 1);
    }

    #[test]
    fn in_files_alone() {
        let mut r = vec![row("Files", "/home/u/Documents/letter.txt"), row("File contents", "/home/u/Documents/work/Invoice.pdf"), row("File contents", "/home/u/x.md")];
        merge("/invoice", &mine(), &mut r);
        assert_eq!(sections(&r), ["Files", "File contents", "File contents", "File contents"]);
        assert_eq!(r[0].subtitle, "Documents · …the café invoice for March…");
        assert_eq!(r.iter().filter(|x| x.path.ends_with("Invoice.pdf")).count(), 1);
        assert_eq!(r[3].path, "/home/u/x.md");
    }
}
