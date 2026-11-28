//! Read aloud (28 Nov, Rust only): what the host's speech service
//! (host/desktop tts.rs) needs apart from any process, tested below.
//!
//!   - the engines and their voices (sherpa-onnx's offline TTS runs all
//!     three: shell/assets/scripts/tts.py), and the voice for a text;
//!   - `chunks`: an answer's Markdown made into what's said, a sentence at a
//!     time, each with its pause: no code, no URLs, no Markdown marks, lists
//!     read as a list;
//!   - `Streamer`: the same for an answer as it streams, a sentence as soon
//!     as it's whole (so speech starts with the first one);
//!   - when an answer is spoken (`speaks_answer`): only to a question asked
//!     by voice, never to a typed one; and when it listens again after
//!     (`listens_after`: Conversation mode);
//!   - `Session`: what is being said, and barge-in (Esc, ✕, a new question,
//!     you starting to talk: it stops at once).

use serde_json::Value;
use std::collections::VecDeque;

// ── Engines and voices ──────────────────────────────────────────────────

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Voice {
    /// the setting's value (`tts.voice`)
    pub id: &'static str,
    pub label: &'static str,
    /// the model's speaker number
    pub sid: u32,
    /// "" English; else the language it speaks (an ISO 639-1 code)
    pub lang: &'static str,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Engine {
    /// the setting's value (`tts.engine`), and tts.py's model id
    pub id: &'static str,
    pub label: &'static str,
    pub detail: &'static str,
    /// the download, and on disk, in MB
    pub download_mb: u32,
    pub disk_mb: u32,
    /// the voices offered in Settings (English); then those used only for
    /// another language's text (a translation)
    pub voices: &'static [Voice],
    pub other_langs: &'static [Voice],
}

const fn v(id: &'static str, label: &'static str, sid: u32, lang: &'static str) -> Voice {
    Voice { id, label, sid, lang }
}

/// Kokoro-82M (v1.0): the most natural, with good pacing; about a fifth of
/// real time on four CPU threads (measured: 0.21–0.23)
const KOKORO_VOICES: [Voice; 11] = [
    v("af_heart", "Heart (American, warm)", 3, ""),
    v("af_bella", "Bella (American, bright)", 2, ""),
    v("af_nicole", "Nicole (American, soft)", 6, ""),
    v("af_sarah", "Sarah (American)", 9, ""),
    v("am_michael", "Michael (American)", 16, ""),
    v("am_puck", "Puck (American, lively)", 18, ""),
    v("am_fenrir", "Fenrir (American, deep)", 14, ""),
    v("bf_emma", "Emma (British)", 21, ""),
    v("bf_isabella", "Isabella (British)", 22, ""),
    v("bm_george", "George (British)", 26, ""),
    v("bm_fable", "Fable (British)", 25, ""),
];
const KOKORO_LANGS: [Voice; 7] = [
    v("ef_dora", "Dora (Spanish)", 28, "es"),
    v("ff_siwis", "Siwis (French)", 30, "fr"),
    v("hf_alpha", "Alpha (Hindi)", 31, "hi"),
    v("if_sara", "Sara (Italian)", 35, "it"),
    v("jf_alpha", "Alpha (Japanese)", 37, "ja"),
    v("pf_dora", "Dora (Portuguese)", 42, "pt"),
    v("zf_xiaobei", "Xiaobei (Chinese)", 45, "zh"),
];
/// Kitten TTS nano (v0.8): small, quick; its English is flatter than Kokoro's
const KITTEN_VOICES: [Voice; 8] = [
    v("kitten-bella", "Bella", 1, ""),
    v("kitten-jasper", "Jasper", 0, ""),
    v("kitten-luna", "Luna", 3, ""),
    v("kitten-bruno", "Bruno", 2, ""),
    v("kitten-rosie", "Rosie", 5, ""),
    v("kitten-hugo", "Hugo", 4, ""),
    v("kitten-kiki", "Kiki", 7, ""),
    v("kitten-leo", "Leo", 6, ""),
];
/// Piper (Amy, medium): the fastest, a fortieth of real time
const PIPER_VOICES: [Voice; 1] = [v("piper-amy", "Amy (American)", 0, "")];

pub const ENGINES: [Engine; 3] = [
    Engine { id: "kokoro", label: "Kokoro", detail: "The most natural voices, with good pacing", download_mb: 350, disk_mb: 385, voices: &KOKORO_VOICES, other_langs: &KOKORO_LANGS },
    Engine { id: "piper", label: "Piper", detail: "The fastest, for a slow computer", download_mb: 67, disk_mb: 79, voices: &PIPER_VOICES, other_langs: &[] },
    Engine { id: "kitten", label: "Kitten", detail: "Small and quick", download_mb: 64, disk_mb: 73, voices: &KITTEN_VOICES, other_langs: &[] },
];

pub const DEFAULT_ENGINE: &str = "kokoro";

/// The engine by its id (Kokoro for anything else)
pub fn engine(id: &str) -> &'static Engine {
    ENGINES.iter().find(|e| e.id == id).unwrap_or(&ENGINES[0])
}

/// The engine chosen (`tts.engine`)
pub fn chosen_engine(cfg: &Value) -> &'static Engine {
    engine(cfg["tts"]["engine"].as_str().unwrap_or("kokoro"))
}

/// The engine to speak with: the one chosen when it's downloaded, else
/// the first that is (`have`: is this engine's model here?)
pub fn usable_engine(cfg: &Value, have: impl Fn(&str) -> bool) -> Option<&'static Engine> {
    let e = chosen_engine(cfg);
    if have(e.id) {
        return Some(e);
    }
    ENGINES.iter().find(|x| have(x.id))
}

/// The speed (`tts.speed`, 0.7–1.5)
pub fn speed(cfg: &Value) -> f32 {
    (cfg["tts"]["speed"].as_f64().unwrap_or(1.0) as f32).clamp(0.7, 1.5)
}

/// The voice for a text: in its language when the engine has one (a
/// translation read in French gets the French voice), else the one
/// chosen, else the engine's first
pub fn voice_for(e: &'static Engine, chosen: &str, lang: &str) -> &'static Voice {
    let lang = base_lang(lang);
    if !lang.is_empty() && lang != "en" {
        if let Some(v) = e.other_langs.iter().find(|v| v.lang == lang) {
            return v;
        }
    }
    e.voices.iter().find(|v| v.id == chosen).unwrap_or(&e.voices[0])
}

/// "pt-BR" → "pt"; "zh-Hans" → "zh"
fn base_lang(lang: &str) -> String {
    lang.split(['-', '_']).next().unwrap_or("").to_ascii_lowercase()
}

/// The language a text's script says, where the script tells it (Hindi,
/// Japanese, Chinese); "" otherwise (the caller may know: a translation's target)
pub fn script_lang(text: &str) -> &'static str {
    let (mut deva, mut kana, mut han, mut letters) = (0, 0, 0, 0);
    for c in text.chars() {
        let u = c as u32;
        if c.is_alphabetic() {
            letters += 1;
        }
        match u {
            0x0900..=0x097F => deva += 1,
            0x3040..=0x30FF => kana += 1,
            0x4E00..=0x9FFF => han += 1,
            _ => {}
        }
    }
    if letters == 0 {
        return "";
    }
    if deva * 3 > letters {
        "hi"
    } else if kana * 5 > letters {
        "ja"
    } else if han * 3 > letters {
        "zh"
    } else {
        ""
    }
}

/// The language a text is said in: the one given, else its script's
pub fn lang_for(text: &str, given: &str) -> String {
    let g = base_lang(given);
    if !g.is_empty() {
        return g;
    }
    script_lang(text).to_string()
}

// ── When it speaks ──────────────────────────────────────────────────────

/// A question that came by voice: Super+J's hold-to-talk, the assistant
/// listening, the wake word, Conversation mode's listening after an answer
pub fn by_voice(source: &str) -> bool {
    matches!(source, "voice" | "wake" | "talk" | "listen" | "follow" | "hold-talk")
}

/// Is this answer spoken by itself? Only to a question asked by voice, and
/// only with "Speak answers to voice questions" on. Typed: never.
pub fn speaks_answer(cfg: &Value, source: &str) -> bool {
    by_voice(source) && cfg["tts"]["speakAnswers"].as_bool().unwrap_or(true)
}

/// Conversation mode: after a spoken answer to a voice question has been
/// said to its end (not stopped), it listens a moment for a follow-up
pub fn listens_after(cfg: &Value, source: &str, said_to_the_end: bool) -> bool {
    said_to_the_end && by_voice(source) && cfg["tts"]["conversation"].as_bool().unwrap_or(false)
}

/// What a voice question's turns tell the model (the assistant puts it just
/// before the question, so the system prompt's start stays cached): an
/// answer to be heard, short and plain, says the most in the least time.
/// Kept short itself: it isn't cached (it follows the minute's time note), and
/// on a busy laptop the model read ~16–25 new prompt tokens a second
pub const VOICE_NOTE: &str = "Spoken reply: one to three short sentences in plain words. No lists or Markdown.";
/// A spoken answer's most tokens (Ollama's num_predict): three sentences
/// with room; a tool call fits too
pub const VOICE_MOST_TOKENS: u32 = 200;

// ── A filler while the answer is made ───────────────────────────────────

/// Said at once when a voice question's answer will be a while: made ahead
/// with the voice (each a few hundred ms), never the same as the last two
pub const FILLERS: [&str; 6] = ["Sure.", "Okay.", "One moment.", "Let me see.", "Alright.", "Let me check."];
/// No words from the model this long after the question: the real answer is
/// more than 1.2 s away (the first piece takes 0.6 s and more to make), so a filler
pub const FILLER_AFTER_MS: u64 = 600;
/// …but not again so soon after the last one (a quick follow-up)
pub const FILLER_GAP_MS: i64 = 8_000;

/// The filler setting (`tts.filler`, on)
pub fn fillers_on(cfg: &Value) -> bool {
    cfg["tts"]["filler"].as_bool().unwrap_or(true)
}

/// A filler for `roll` (any number), not one of the `recent` ones
pub fn pick_filler(recent: &[usize], roll: u64) -> usize {
    let free: Vec<usize> = (0..FILLERS.len()).filter(|i| !recent.contains(i)).collect();
    if free.is_empty() {
        return (roll as usize) % FILLERS.len();
    }
    free[(roll as usize) % free.len()]
}

// ── What's said ─────────────────────────────────────────────────────────

/// One piece said: a sentence (or the first part of a long first one), and
/// the silence after it
#[derive(Clone, Debug, PartialEq)]
pub struct Chunk {
    pub text: String,
    pub pause_ms: u32,
    /// a little slower for the dense ones (numbers, symbols)
    pub pace: f32,
}

/// What `chunks` remembers across the pieces of one answer
#[derive(Clone, Debug, Default)]
pub struct Ctx {
    /// "The code is on screen." said once an answer
    pub said_code: bool,
}

/// The pause after a sentence, by how it ends
fn pause_after(s: &str, line_end: bool) -> u32 {
    let base = match s.trim_end_matches(['"', '\'', ')', '”', '’']).chars().last() {
        Some('?') => 260,
        Some('!') => 220,
        Some('…') => 380,
        Some(':') => 200,
        Some(';') => 160,
        Some(',') => 90,
        _ => 180,
    };
    if line_end {
        base + 120
    } else {
        base
    }
}

/// A sentence's pace: dense ones (many digits or symbols) a little slower
fn pace_of(s: &str) -> f32 {
    let n = s.chars().count().max(1);
    let dense = s.chars().filter(|c| c.is_ascii_digit() || "%/$€£°+=×#@".contains(*c)).count();
    if dense * 6 > n {
        0.92
    } else {
        1.0
    }
}

/// The site a URL is on ("en.wikipedia.org"), said in its place
fn site_of(url: &str) -> String {
    let rest = url.split("://").nth(1).unwrap_or(url);
    let host = rest.split(['/', '?', '#', ':']).next().unwrap_or("");
    host.trim_start_matches("www.").to_string()
}

/// One line's inline Markdown made plain: links to their words, URLs to
/// their site, code to its words (short) or "this code", marks gone
fn inline(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    let chars: Vec<char> = line.chars().collect();
    let mut i = 0;
    let at = |i: usize, p: &str| p.chars().enumerate().all(|(k, pc)| chars.get(i + k) == Some(&pc));
    while i < chars.len() {
        let c = chars[i];
        // ![alt](url) and [words](url)
        if c == '[' || (c == '!' && chars.get(i + 1) == Some(&'[')) {
            let img = c == '!';
            let start = if img { i + 2 } else { i + 1 };
            if let Some(close) = (start..chars.len()).find(|&j| chars[j] == ']') {
                if chars.get(close + 1) == Some(&'(') {
                    if let Some(end) = (close + 2..chars.len()).find(|&j| chars[j] == ')') {
                        let words: String = chars[start..close].iter().collect();
                        if !img || !words.trim().is_empty() {
                            out.push_str(&words);
                        }
                        i = end + 1;
                        continue;
                    }
                }
            }
        }
        // `code`
        if c == '`' {
            if let Some(end) = (i + 1..chars.len()).find(|&j| chars[j] == '`') {
                let code: String = chars[i + 1..end].iter().collect();
                let plain = code.chars().all(|c| c.is_alphanumeric() || " .-+'".contains(c));
                out.push_str(if code.chars().count() <= 32 && plain { code.as_str() } else { "this code" });
                i = end + 1;
                continue;
            }
        }
        // a URL: its site
        if (i == 0 || !chars[i - 1].is_alphanumeric()) && (at(i, "https://") || at(i, "http://") || at(i, "www.")) {
            let end = (i..chars.len()).find(|&j| chars[j].is_whitespace() || chars[j] == ')' || chars[j] == '>').unwrap_or(chars.len());
            let url: String = chars[i..end].iter().collect();
            let url = url.trim_end_matches(['.', ',', ';', ':', '!', '?']);
            out.push_str(&site_of(url));
            i += url.chars().count();
            continue;
        }
        // <tags>
        if c == '<' {
            if let Some(end) = (i + 1..chars.len().min(i + 40)).find(|&j| chars[j] == '>') {
                let tag: String = chars[i + 1..end].iter().collect();
                if (tag.chars().next().is_some_and(|c| c.is_ascii_alphabetic() || c == '/') && !tag.contains(' ')) || tag.starts_with("br") {
                    out.push(' ');
                    i = end + 1;
                    continue;
                }
            }
        }
        // emphasis marks: * and ~ always; _ only at a word's edge (snake_case stays)
        if c == '*' || c == '~' {
            i += 1;
            continue;
        }
        if c == '_' {
            let before = i > 0 && chars[i - 1].is_alphanumeric();
            let after = chars.get(i + 1).is_some_and(|c| c.is_alphanumeric());
            if !(before && after) {
                i += 1;
                continue;
            }
        }
        out.push(c);
        i += 1;
    }
    words(&out)
}

/// Symbols said as words, and what can't be said dropped (emoji)
fn words(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let chars: Vec<char> = s.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        let next = chars.get(i + 1).copied();
        match c {
            '°' => {
                out.push_str(match next {
                    Some('C') => {
                        i += 1;
                        " degrees Celsius"
                    }
                    Some('F') => {
                        i += 1;
                        " degrees Fahrenheit"
                    }
                    _ => " degrees",
                });
            }
            '&' => out.push_str(" and "),
            '→' | '⇒' => out.push_str(" to "),
            '-' if next == Some('>') => {
                out.push_str(" to ");
                i += 1;
            }
            '=' if next == Some('>') => {
                out.push_str(" to ");
                i += 1;
            }
            '•' | '·' | '|' => out.push_str(", "),
            '#' => {}
            c if is_emoji(c) => {}
            c => out.push(c),
        }
        i += 1;
    }
    let s = out.replace("e.g.", "for example").replace("i.e.", "that is").replace(" etc.", " and so on.");
    s.split_whitespace().collect::<Vec<_>>().join(" ").replace(" ,", ",").replace(" .", ".").replace(",,", ",")
}

fn is_emoji(c: char) -> bool {
    matches!(c as u32, 0x1F000..=0x1FAFF | 0x2600..=0x27BF | 0xFE0F | 0x200D | 0x2B50 | 0x2B55 | 0x231A..=0x23FF)
}

/// A list item's marker, if the line is one ("- ", "* ", "+ ", "1. ", "2) ")
fn list_item(line: &str) -> Option<&str> {
    let t = line.trim_start();
    for m in ["- ", "* ", "+ ", "• "] {
        if let Some(r) = t.strip_prefix(m) {
            return Some(r.trim_start_matches("[ ] ").trim_start_matches("[x] "));
        }
    }
    let digits = t.chars().take_while(|c| c.is_ascii_digit()).count();
    if digits > 0 && digits < 4 {
        let r = &t[digits..];
        if let Some(r) = r.strip_prefix(". ").or_else(|| r.strip_prefix(") ")) {
            return Some(r);
        }
    }
    None
}

/// The text said for some Markdown: its lines made plain, each ending as
/// a sentence does (a heading, a list item, a table row), code left on the
/// screen. Units are separated by "\n" (each one ends with a pause).
pub fn speakable(md: &str, cx: &mut Ctx) -> Vec<String> {
    let mut units: Vec<String> = Vec::new();
    let mut in_code = false;
    let mut para = String::new();
    let flush = |para: &mut String, units: &mut Vec<String>| {
        let p = para.trim().to_string();
        if !p.is_empty() {
            units.push(p);
        }
        para.clear();
    };
    for raw in md.lines() {
        let line = raw.trim_end();
        let t = line.trim_start();
        if t.starts_with("```") || t.starts_with("~~~") {
            if !in_code {
                flush(&mut para, &mut units);
                if !cx.said_code {
                    cx.said_code = true;
                    units.push("The code is on screen.".into());
                }
            }
            in_code = !in_code;
            continue;
        }
        if in_code {
            continue;
        }
        if t.is_empty() {
            flush(&mut para, &mut units);
            continue;
        }
        // a rule, or a table's separator row
        if t.chars().all(|c| "-*_=|: ".contains(c)) {
            flush(&mut para, &mut units);
            continue;
        }
        // headings, list items, table rows, quotes: a unit each
        let (body, own) = if let Some(h) = t.strip_prefix('#') {
            (h.trim_start_matches('#').trim(), true)
        } else if let Some(item) = list_item(t) {
            (item, true)
        } else if t.starts_with('|') {
            (t, true)
        } else if let Some(q) = t.strip_prefix('>') {
            (q.trim_start_matches('>').trim(), false)
        } else {
            (t, false)
        };
        let plain = if t.starts_with('|') {
            t.trim_matches('|').split('|').map(inline).filter(|c| !c.is_empty()).collect::<Vec<_>>().join(", ")
        } else {
            inline(body)
        };
        if plain.is_empty() {
            continue;
        }
        if own {
            flush(&mut para, &mut units);
            units.push(end_as_sentence(&plain));
        } else {
            if !para.is_empty() {
                para.push(' ');
            }
            para.push_str(&plain);
        }
    }
    flush(&mut para, &mut units);
    units
}

/// A fragment ("Restart the router") ends as a sentence would, for its pause
fn end_as_sentence(s: &str) -> String {
    let s = s.trim();
    match s.chars().last() {
        Some(c) if ".!?…:;".contains(c) => s.to_string(),
        Some(_) => format!("{s}."),
        None => String::new(),
    }
}

const ABBREV: [&str; 16] = ["mr", "mrs", "ms", "dr", "st", "vs", "no", "jr", "sr", "prof", "inc", "ltd", "approx", "fig", "mt", "u.s"];

/// The sentences of a unit (a paragraph, an item): split after . ! ? …
/// when the next word starts as a sentence does; not after an
/// abbreviation, an initial or inside a number. A long one is split at a
/// comma, so nothing waits too long to be said.
pub fn sentences(unit: &str) -> Vec<String> {
    let chars: Vec<char> = unit.chars().collect();
    let mut out = Vec::new();
    let mut start = 0;
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if matches!(c, '.' | '!' | '?' | '…' | '。' | '！' | '？') {
            let mut j = i + 1;
            while j < chars.len() && matches!(chars[j], '.' | '!' | '?' | '"' | '\'' | ')' | '”' | '’' | '」') {
                j += 1;
            }
            let cjk = matches!(c, '。' | '！' | '？');
            let at_end = j >= chars.len();
            let gap = j < chars.len() && chars[j].is_whitespace();
            let next = chars[j..].iter().find(|c| !c.is_whitespace()).copied();
            let starts = next.is_some_and(|n| n.is_uppercase() || n.is_ascii_digit() || "\"'“‘(¿¡".contains(n) || !n.is_alphabetic() || !n.is_ascii());
            let word: String = chars[start..i].iter().rev().take_while(|c| !c.is_whitespace()).collect::<Vec<_>>().into_iter().rev().collect();
            let w = word.trim_start_matches(['(', '"', '\'']).to_lowercase();
            let abbrev = c == '.' && (ABBREV.contains(&w.as_str()) || (w.chars().count() == 1 && w.chars().all(char::is_alphabetic)));
            if at_end || cjk || (gap && starts && !abbrev) {
                let s: String = chars[start..j].iter().collect();
                if !s.trim().is_empty() {
                    out.push(s.trim().to_string());
                }
                start = j;
                i = j;
                continue;
            }
        }
        i += 1;
    }
    let tail: String = chars[start..].iter().collect();
    if !tail.trim().is_empty() {
        out.push(tail.trim().to_string());
    }
    out.into_iter().flat_map(|s| split_long(&s, 220)).collect()
}

/// A sentence longer than `most` chars, cut at its last comma (or ; or a
/// dash) before that, then again
fn split_long(s: &str, most: usize) -> Vec<String> {
    let mut out = Vec::new();
    let mut rest = s.trim().to_string();
    while rest.chars().count() > most {
        let head: String = rest.chars().take(most).collect();
        let cut = [", ", "; ", " — ", " – ", " - "].iter().filter_map(|p| head.rfind(p).map(|k| k + p.len() - 1)).max();
        let Some(k) = cut.filter(|&k| k > most / 4) else { break };
        out.push(rest[..k].trim().to_string());
        rest = rest[k..].trim().to_string();
    }
    if !rest.is_empty() {
        out.push(rest);
    }
    out
}

/// Words that join one clause to the next: a first piece may end before one
const JOINS: [&str; 15] = ["where", "which", "because", "so", "when", "while", "and", "but", "or", "if", "since", "especially", "though", "although", "unless"];

/// A piece after the first is at most this many words (a longer sentence is
/// cut at a comma, else before a joining word), so the next is made in time
const MOST_WORDS: usize = 18;
/// A sentence shorter than this goes with the next (no choppy gaps)
const FEWEST_WORDS: usize = 5;

/// What's said for some Markdown, a chunk a sentence (a long one in pieces)
pub fn chunks(md: &str, cx: &mut Ctx) -> Vec<Chunk> {
    let mut out = Vec::new();
    for unit in speakable(md, cx) {
        let ss = sentences(&unit);
        let n = ss.len();
        for (k, s) in ss.into_iter().enumerate() {
            let last = k + 1 == n;
            let pieces = split_words(&s, MOST_WORDS);
            let m = pieces.len();
            for (i, p) in pieces.into_iter().enumerate() {
                let p = if i + 1 < m { open_end(p) } else { p };
                let pause = if i + 1 < m { if p.ends_with(',') { 90 } else { 40 } } else { pause_after(&p, last) };
                out.push(Chunk { pause_ms: pause, pace: pace_of(&p), text: p });
            }
        }
    }
    out
}

/// A sentence of more than `most` words in pieces: each cut after its last
/// comma (or ; :) within `most` words, else before a joining word; every
/// piece at least FEWEST_WORDS + 1 words
pub fn split_words(s: &str, most: usize) -> Vec<String> {
    let w: Vec<&str> = s.split_whitespace().collect();
    if w.len() <= most {
        return vec![s.trim().to_string()];
    }
    let lo = FEWEST_WORDS + 1;
    let hi = most.min(w.len().saturating_sub(lo));
    let comma = (lo..=hi).rev().find(|&i| w[i - 1].ends_with([',', ';', ':']));
    let join = || (lo..=hi).rev().find(|&i| JOINS.contains(&w[i].to_lowercase().as_str()));
    let Some(cut) = comma.or_else(join) else { return vec![s.trim().to_string()] };
    let mut v = vec![w[..cut].join(" ")];
    v.extend(split_words(&w[cut..].join(" "), most));
    v
}

/// Where the first clause of a text ends (bytes), when it's 4 to 12 words
/// and ends at a comma (or ; : —), or 4 to 10 words before a joining word:
/// said first, on its own, so speech starts before the sentence is whole
pub fn first_clause(t: &str) -> Option<usize> {
    let mut words = 0;
    let mut prev_end = 0;
    for (start, word) in word_spans(t) {
        let bare = word.to_lowercase().trim_matches(|c: char| !c.is_alphanumeric()).to_string();
        if JOINS.contains(&bare.as_str()) && (4..=10).contains(&words) {
            return Some(prev_end);
        }
        words += 1;
        prev_end = start + word.len();
        if words > 12 {
            return None;
        }
        // (a sentence's end first: no clause to cut)
        if word.ends_with(['.', '!', '?', '…']) {
            return None;
        }
        if (4..=12).contains(&words) && word.ends_with([',', ';', ':', '—']) && t[prev_end..].starts_with(char::is_whitespace) {
            return Some(prev_end);
        }
    }
    None
}

fn word_spans(t: &str) -> impl Iterator<Item = (usize, &str)> {
    t.split_whitespace().map(move |w| (w.as_ptr() as usize - t.as_ptr() as usize, w))
}

/// A piece cut before a joining word ends with a comma: said on its own,
/// a bare clause sounded like the end of a sentence (its voice fell, heard
/// in the samples); with a comma it stays open
fn open_end(p: String) -> String {
    if p.ends_with([',', ';', ':', '—', '.', '!', '?', '…']) {
        p
    } else {
        format!("{p},")
    }
}

/// The very first chunk said, kept short so speech starts at once: its
/// first clause on its own (see first_clause)
pub fn quick_start(mut v: Vec<Chunk>) -> Vec<Chunk> {
    let Some(first) = v.first().cloned() else { return v };
    if let Some(k) = first_clause(&first.text) {
        let (a, b) = (open_end(first.text[..k].trim().to_string()), first.text[k..].trim().to_string());
        if !b.is_empty() {
            v[0] = Chunk { pause_ms: if a.ends_with(',') { 90 } else { 40 }, pace: first.pace, text: a };
            v.insert(1, Chunk { text: b, ..first });
        }
    }
    v
}

/// Short chunks joined to the next one (never the first: it starts speech);
/// `held`: one kept back from before, waiting for the next; at the end
/// (`last`), whatever is held goes too
pub fn merge_short(v: Vec<Chunk>, held: &mut Option<Chunk>, first_said: bool, last: bool) -> Vec<Chunk> {
    let mut out = Vec::new();
    let mut said = first_said;
    for c in v {
        let c = match held.take() {
            Some(h) => Chunk { text: format!("{} {}", h.text, c.text), pace: h.pace.min(c.pace), pause_ms: c.pause_ms },
            None => c,
        };
        if said && c.text.split_whitespace().count() < FEWEST_WORDS {
            *held = Some(c);
            continue;
        }
        said = true;
        out.push(c);
    }
    if last {
        out.extend(held.take());
    }
    out
}

/// An answer as it streams: the sentences whole so far, each once; the
/// first clause as soon as it's there
#[derive(Clone, Debug, Default)]
pub struct Streamer {
    /// the text as last seen, and how much of it is said (bytes)
    seen: String,
    said: usize,
    cx: Ctx,
    started: bool,
    held: Option<Chunk>,
}

impl Streamer {
    /// The text so far: the chunks that are now whole. A text that no
    /// longer starts with what was said (the words were replaced) starts over.
    pub fn update(&mut self, text: &str) -> Vec<Chunk> {
        if !text.starts_with(&self.seen[..self.said]) {
            self.said = 0;
        }
        self.seen = text.to_string();
        let rest = &text[self.said..];
        let cut = match safe_cut(&text[..self.said], rest) {
            Some(c) => c,
            // (nothing whole yet: the first clause, if it's there)
            None if !self.started && self.said == 0 && plain_line(rest) => match first_clause(rest) {
                Some(k) => {
                    let piece = open_end(rest[..k].trim_end().to_string());
                    self.said = k;
                    let v = chunks(&piece, &mut self.cx);
                    if v.is_empty() {
                        return v;
                    }
                    self.started = true;
                    return v.into_iter().map(|c| Chunk { pause_ms: if c.text.ends_with(',') { 90 } else { 40 }, ..c }).collect();
                }
                None => return Vec::new(),
            },
            None => return Vec::new(),
        };
        let piece = rest[..cut].to_string();
        self.said += cut;
        self.out(&piece, false)
    }

    /// The whole text: whatever wasn't said yet
    pub fn finish(&mut self, text: &str) -> Vec<Chunk> {
        if !text.starts_with(&self.seen[..self.said]) {
            self.said = 0;
        }
        self.seen = text.to_string();
        let piece = text[self.said..].to_string();
        self.said = text.len();
        self.out(&piece, true)
    }

    fn out(&mut self, piece: &str, last: bool) -> Vec<Chunk> {
        let mut v = chunks(piece, &mut self.cx);
        if !self.started && !v.is_empty() {
            v = quick_start(v);
        }
        let v = merge_short(v, &mut self.held, self.started, last);
        if !v.is_empty() {
            self.started = true;
        }
        v
    }
}

/// A line that's plain words so far (not code, a list, a table or a heading
/// still being written): its first clause can be said already
fn plain_line(t: &str) -> bool {
    let t = t.trim_start();
    !t.contains('\n') && t.split_whitespace().next().is_some_and(|w| w.chars().next().is_some_and(|c| c.is_alphabetic() || c == '"' || c == '*'))
        && list_item(t).is_none() && !t.starts_with('#') && !t.starts_with('|') && !t.starts_with('`') && !t.starts_with('>')
}

/// Where the text not yet said can be cut now (bytes into `rest`): after
/// its last whole line, or its last whole sentence; never inside a code
/// block (``` counted from the start), nor in a line still being written
/// that may yet turn out to be a list item or a table
fn safe_cut(before: &str, rest: &str) -> Option<usize> {
    let fences_before = count_fences(before);
    let mut best = None;
    // whole lines
    let mut at = 0;
    for (k, ch) in rest.char_indices() {
        if ch == '\n' {
            at = k + 1;
            if (fences_before + count_fences(&rest[..at])) % 2 == 0 {
                best = Some(at);
            }
        }
    }
    // the line being written: up to its last sentence end followed by a space
    let line = &rest[at..];
    if (fences_before + count_fences(&rest[..at])) % 2 == 0 && !line.trim_start().starts_with("```") && !line.trim_start().starts_with('|') {
        let ss = sentences(line);
        if ss.len() >= 2 {
            // (everything up to where the last sentence begins)
            let last = ss.last().unwrap();
            if let Some(k) = line.rfind(last.as_str()) {
                if k > 0 {
                    best = Some(at + k);
                }
            }
        }
    }
    best
}

fn count_fences(s: &str) -> usize {
    s.lines().filter(|l| l.trim_start().starts_with("```") || l.trim_start().starts_with("~~~")).count()
}

// ── What is being said, and barge-in ────────────────────────────────────

/// Why speech stopped
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Why {
    /// Esc
    Escape,
    /// ✕, or what it was reading closed
    Close,
    /// a new question
    Question,
    /// you started to talk (Super+J, the wake word)
    Talk,
    /// its Stop button (Read aloud pressed again)
    Button,
    /// something else to say
    Replaced,
    /// all said
    Done,
}

impl Why {
    pub fn word(self) -> &'static str {
        match self {
            Why::Escape => "esc",
            Why::Close => "close",
            Why::Question => "question",
            Why::Talk => "talk",
            Why::Button => "button",
            Why::Replaced => "replaced",
            Why::Done => "done",
        }
    }
    pub fn from_word(w: &str) -> Why {
        match w {
            "esc" | "escape" => Why::Escape,
            "close" => Why::Close,
            "question" | "ask" => Why::Question,
            "talk" | "listen" => Why::Talk,
            "replaced" => Why::Replaced,
            _ => Why::Button,
        }
    }
}

/// A sentence made, waiting to be played
#[derive(Clone, Debug, PartialEq)]
pub struct Ready {
    pub seq: u64,
    pub wav: String,
    pub ms: u64,
    pub levels: Vec<f32>,
}

/// One thing being said: a Read aloud, or an answer as it streams
#[derive(Clone, Debug, Default)]
pub struct Speech {
    pub id: u64,
    /// what it reads ("assistant", "sidebar:3", "textactions"…): its button shows Stop
    pub key: String,
    /// where the question came from (when-to-speak, Conversation mode)
    pub source: String,
    pub lang: String,
    /// more text may come (a streaming answer)
    pub open: bool,
    /// sentences sent to be made, and the next one's number
    pub asked: u64,
    pub next_seq: u64,
    /// made, in order, waiting their turn
    pub ready: VecDeque<Ready>,
    /// the one playing
    pub playing: Option<u64>,
    /// the next to play, and those that couldn't be made (passed over)
    pub play_seq: u64,
    pub skipped: Vec<u64>,
    pub streamer: Streamer,
}

/// What is being said now; barge-in stops it at once
#[derive(Debug, Default)]
pub struct Session {
    pub cur: Option<Speech>,
    last_id: u64,
}

impl Session {
    /// Start saying something new: whatever was being said stops (its id back, to cancel)
    pub fn begin(&mut self, key: &str, source: &str, lang: &str, open: bool) -> (u64, Option<u64>) {
        let old = self.stop(Why::Replaced);
        self.last_id += 1;
        self.cur = Some(Speech { id: self.last_id, key: key.into(), source: source.into(), lang: lang.into(), open, ..Default::default() });
        (self.last_id, old)
    }

    /// Stop now: the id stopped (to cancel what's being made, and the player)
    pub fn stop(&mut self, _why: Why) -> Option<u64> {
        self.cur.take().map(|s| s.id)
    }

    pub fn speaking(&self) -> bool {
        self.cur.is_some()
    }

    pub fn key(&self) -> &str {
        self.cur.as_ref().map_or("", |s| s.key.as_str())
    }

    pub fn is(&self, id: u64) -> bool {
        self.cur.as_ref().is_some_and(|s| s.id == id)
    }

    /// The seq numbers for chunks about to be sent to be made
    pub fn asked(&mut self, n: usize) -> Vec<u64> {
        let Some(s) = &mut self.cur else { return Vec::new() };
        let v: Vec<u64> = (s.next_seq..s.next_seq + n as u64).collect();
        s.next_seq += n as u64;
        s.asked += n as u64;
        v
    }

    /// A sentence came back made (or failed: `r` None); the next to play, if it's its turn
    pub fn made(&mut self, id: u64, seq: u64, r: Option<Ready>) -> Option<Ready> {
        let s = self.cur.as_mut().filter(|s| s.id == id)?;
        s.asked = s.asked.saturating_sub(1);
        match r {
            Some(r) => {
                let at = s.ready.iter().position(|x| x.seq > r.seq).unwrap_or(s.ready.len());
                s.ready.insert(at, r);
            }
            // (one that couldn't be made is skipped)
            None => s.skipped.push(seq),
        }
        self.next_to_play()
    }

    /// The next sentence to play, when nothing plays and it's made
    pub fn next_to_play(&mut self) -> Option<Ready> {
        let s = self.cur.as_mut()?;
        if s.playing.is_some() {
            return None;
        }
        // (skipped ones: failed, or cancelled)
        while let Some(k) = s.skipped.iter().position(|&q| q == s.play_seq) {
            s.skipped.swap_remove(k);
            s.play_seq += 1;
        }
        while s.ready.front().is_some_and(|r| r.seq < s.play_seq) {
            s.ready.pop_front();
        }
        if s.ready.front().is_some_and(|r| r.seq == s.play_seq) {
            let r = s.ready.pop_front().unwrap();
            s.playing = Some(r.seq);
            s.play_seq += 1;
            return Some(r);
        }
        None
    }

    /// A piece made, for a streaming player: every made piece whose turn
    /// has come, in order (the host counts what it still plays)
    pub fn made_stream(&mut self, id: u64, seq: u64, r: Option<Ready>) -> Vec<Ready> {
        let mut v: Vec<Ready> = self.made(id, seq, r).into_iter().collect();
        if let Some(s) = &mut self.cur {
            s.playing = None;
        }
        v.extend(self.take_in_order());
        v
    }

    /// Every made piece whose turn has come, in order
    pub fn take_in_order(&mut self) -> Vec<Ready> {
        let mut v = Vec::new();
        while let Some(r) = self.next_to_play() {
            if let Some(s) = &mut self.cur {
                s.playing = None;
            }
            v.push(r);
        }
        v
    }

    /// A sentence finished playing: the next, if made
    pub fn played(&mut self, id: u64, seq: u64) -> Option<Ready> {
        let s = self.cur.as_mut().filter(|s| s.id == id)?;
        if s.playing == Some(seq) {
            s.playing = None;
        }
        self.next_to_play()
    }

    /// No more text comes (the answer is whole)
    pub fn close_text(&mut self) {
        if let Some(s) = &mut self.cur {
            s.open = false;
        }
    }

    /// All of it said: nothing more to come, to make, or to play
    pub fn all_said(&self) -> bool {
        self.cur.as_ref().is_some_and(|s| !s.open && s.asked == 0 && s.ready.is_empty() && s.playing.is_none())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn said(md: &str) -> Vec<String> {
        chunks(md, &mut Ctx::default()).into_iter().map(|c| c.text).collect()
    }

    #[test]
    fn markdown_code_and_urls_are_not_read() {
        assert_eq!(said("**Sure!** It's *really* easy."), vec!["Sure!", "It's really easy."]);
        assert_eq!(said("See [the docs](https://example.com/x) or https://www.rust-lang.org/learn."), vec!["See the docs or rust-lang.org."]);
        assert_eq!(said("Run this:\n\n```sh\nrm -rf /tmp/x\n```\n\nThen restart."), vec!["Run this:", "The code is on screen.", "Then restart."]);
        // (code blocks: said once an answer)
        assert_eq!(said("A:\n```\nx\n```\nB:\n```\ny\n```"), vec!["A:", "The code is on screen.", "B:"]);
        assert_eq!(said("Use `git status` then `let x = vec![1, 2];`."), vec!["Use git status then this code."]);
        assert_eq!(said("# Weather today\nIt's 18°C."), vec!["Weather today.", "It's 18 degrees Celsius."]);
        assert_eq!(said("snake_case stays, _this_ doesn't 🎉"), vec!["snake_case stays, this doesn't"]);
        assert_eq!(said("Rock & roll -> fun"), vec!["Rock and roll to fun"]);
        assert_eq!(said("> A quote here."), vec!["A quote here."]);
        assert_eq!(said("![](pic.png)Done."), vec!["Done."]);
    }

    #[test]
    fn lists_and_tables_read_naturally() {
        assert_eq!(said("Three things:\n- Restart the router\n- Forget the network\n1. Check airplane mode"), vec!["Three things:", "Restart the router.", "Forget the network.", "Check airplane mode."]);
        assert_eq!(said("| Day | Temp |\n|---|---|\n| Mon | 18 |"), vec!["Day, Temp.", "Mon, 18."]);
        let c = chunks("Intro:\n- One\n- Two", &mut Ctx::default());
        // (an item ends with a longer pause than a sentence inside a paragraph)
        assert!(c[1].pause_ms > pause_after("One.", false));
    }

    #[test]
    fn sentences_split_where_a_sentence_ends() {
        assert_eq!(sentences("Hello there. How are you? Great!"), vec!["Hello there.", "How are you?", "Great!"]);
        assert_eq!(sentences("Dr. Smith paid $3.50 for it. Done."), vec!["Dr. Smith paid $3.50 for it.", "Done."]);
        assert_eq!(sentences("J. R. R. Tolkien wrote it."), vec!["J. R. R. Tolkien wrote it."]);
        assert_eq!(sentences("It's 5 p.m. now"), vec!["It's 5 p.m. now"]);
        assert_eq!(sentences("Wait… what?! \"Yes.\" Ok"), vec!["Wait… what?!", "\"Yes.\"", "Ok"]);
        assert_eq!(sentences("你好。今天很好。"), vec!["你好。", "今天很好。"]);
        let long = format!("{}, {}", "a".repeat(150), "b".repeat(150));
        assert_eq!(sentences(&long).len(), 2);
    }

    #[test]
    fn pauses_follow_punctuation() {
        assert!(pause_after("Really?", false) > pause_after("Yes.", false));
        assert!(pause_after("Well…", false) > pause_after("Really?", false));
        assert!(pause_after("Yes.", true) > pause_after("Yes.", false));
        assert!(pace_of("It's 12.5% of 300 = 37.5") < 1.0);
        assert_eq!(pace_of("Hello, how are you?"), 1.0);
    }

    #[test]
    fn the_first_sentence_starts_quickly() {
        // (its first clause on its own, then the rest; a sentence over 18 words cut at a comma)
        let v = quick_start(chunks("Sure, it's eighteen degrees and sunny in Bengaluru right now, with a light breeze from the west and clear skies. Later it rains.", &mut Ctx::default()));
        let t: Vec<&str> = v.iter().map(|c| c.text.as_str()).collect();
        assert_eq!(t, vec!["Sure, it's eighteen degrees,", "and sunny in Bengaluru right now,", "with a light breeze from the west and clear skies.", "Later it rains."]);
        assert!(v[0].pause_ms <= 90);
        // (short: as it was)
        assert_eq!(quick_start(chunks("Hi. Yes.", &mut Ctx::default())).len(), 2);
    }

    #[test]
    fn the_first_clause_and_pieces_of_long_sentences() {
        let t = "To improve your home Wi-Fi speed, start by";
        assert_eq!(first_clause(t).map(|k| &t[..k]), Some("To improve your home Wi-Fi speed,"));
        let t = "A black hole is a region of space where gravity";
        assert_eq!(first_clause(t).map(|k| &t[..k]), Some("A black hole is a region of space"));
        assert_eq!(first_clause("Hi there. How are you, then"), None);
        assert_eq!(first_clause("Yes, I can do that for you"), None);
        assert_eq!(first_clause("Yes, I can do it"), None);
        // (a comma in a number isn't a clause)
        assert_eq!(first_clause("It costs about 3,000 rupees"), None);
        let long = "If possible, replace your router with a newer model that supports Wi-Fi 6, which handles many devices at once much better than older ones do.";
        let p = split_words(long, 18);
        assert_eq!(p, vec!["If possible, replace your router with a newer model that supports Wi-Fi 6,", "which handles many devices at once much better than older ones do."]);
        assert_eq!(split_words("Short and sweet.", 18), vec!["Short and sweet."]);
        // (short ones join the next; never the first; the last flushes)
        let c = |t: &str| Chunk { text: t.into(), pause_ms: 100, pace: 1.0 };
        let mut held = None;
        let v = merge_short(vec![c("Sure!"), c("Okay."), c("Here is a longer sentence.")], &mut held, false, false);
        assert_eq!(v.iter().map(|c| c.text.as_str()).collect::<Vec<_>>(), vec!["Sure!", "Okay. Here is a longer sentence."]);
        let v = merge_short(vec![c("Done.")], &mut held, true, false);
        assert!(v.is_empty() && held.is_some());
        let v = merge_short(vec![], &mut held, true, true);
        assert_eq!(v[0].text, "Done.");
    }

    #[test]
    fn streaming_says_each_sentence_once_when_whole() {
        let mut s = Streamer::default();
        assert!(s.update("Sure").is_empty());
        // (a sentence is said as soon as the next one begins)
        assert_eq!(s.update("Sure! It's").into_iter().map(|c| c.text).collect::<Vec<_>>(), vec!["Sure!"]);
        // (a short one waits to go with the next)
        assert!(s.update("Sure! It's sunny. Later").is_empty());
        assert!(s.update("Sure! It's sunny. Later it").is_empty());
        let b: Vec<String> = s.finish("Sure! It's sunny. Later it rains.").into_iter().map(|c| c.text).collect();
        assert_eq!(b, vec!["It's sunny. Later it rains."]);
        // (the first clause goes before its sentence is whole)
        let mut s = Streamer::default();
        assert!(s.update("To improve your").is_empty());
        assert_eq!(s.update("To improve your home Wi-Fi speed, start").into_iter().map(|c| c.text).collect::<Vec<_>>(), vec!["To improve your home Wi-Fi speed,"]);
        let r: Vec<String> = s.finish("To improve your home Wi-Fi speed, start by moving the router up high.").into_iter().map(|c| c.text).collect();
        assert_eq!(r, vec!["start by moving the router up high."]);
        // (a code block is held until it closes, and isn't read)
        let mut s = Streamer::default();
        assert_eq!(s.update("Try:\n```\nls -la\n").iter().map(|c| c.text.as_str()).collect::<Vec<_>>(), vec!["Try:"]);
        assert!(s.update("Try:\n```\nls -la\nmore. Words. Here\n").is_empty());
        let c: Vec<String> = s.update("Try:\n```\nls -la\nmore. Words. Here\n```\nDone. Next").into_iter().map(|c| c.text).collect();
        assert_eq!(c, vec!["The code is on screen."]);
        // (a list item in a line still written waits for its line)
        let mut s = Streamer::default();
        assert_eq!(s.update("Steps:\n- One. Two").iter().map(|c| c.text.as_str()).collect::<Vec<_>>(), vec!["Steps:"]);
        // (replaced words start over)
        let mut s = Streamer::default();
        s.update("Let me check. Hmm");
        let d: Vec<String> = s.finish("It's 18 degrees.").into_iter().map(|c| c.text).collect();
        assert_eq!(d, vec!["It's 18 degrees."]);
    }

    #[test]
    fn spoken_only_when_asked_by_voice() {
        let on = json!({});
        assert!(speaks_answer(&on, "voice"));
        assert!(speaks_answer(&on, "wake"));
        assert!(speaks_answer(&on, "follow"));
        for typed in ["keys", "island", "hold", "sidebar", "spotlight", "circle", "textactions", ""] {
            assert!(!speaks_answer(&on, typed), "{typed}");
        }
        let off = json!({"tts": {"speakAnswers": false}});
        assert!(!speaks_answer(&off, "voice"));
        // Conversation mode: off by default; only after an answer said to its end
        assert!(!listens_after(&on, "voice", true));
        let conv = json!({"tts": {"conversation": true}});
        assert!(listens_after(&conv, "voice", true));
        assert!(!listens_after(&conv, "voice", false));
        assert!(!listens_after(&conv, "keys", true));
    }

    #[test]
    fn fillers_never_repeat_the_last_two() {
        let mut recent: Vec<usize> = Vec::new();
        for roll in 0..50u64 {
            let f = pick_filler(&recent, roll * 7919);
            assert!(!recent.contains(&f));
            recent.push(f);
            if recent.len() > 2 {
                recent.remove(0);
            }
        }
        assert!(fillers_on(&json!({})));
        assert!(!fillers_on(&json!({"tts": {"filler": false}})));
    }

    #[test]
    fn engines_voices_and_languages() {
        assert_eq!(chosen_engine(&json!({})).id, "kokoro");
        assert_eq!(chosen_engine(&json!({"tts": {"engine": "piper"}})).id, "piper");
        assert_eq!(chosen_engine(&json!({"tts": {"engine": "nope"}})).id, "kokoro");
        let k = engine("kokoro");
        assert_eq!(voice_for(k, "bm_george", "").sid, 26);
        assert_eq!(voice_for(k, "unknown", "").id, "af_heart");
        assert_eq!(voice_for(k, "bm_george", "fr").id, "ff_siwis");
        assert_eq!(voice_for(k, "bm_george", "pt-BR").id, "pf_dora");
        assert_eq!(voice_for(k, "bm_george", "de").id, "bm_george");
        assert_eq!(voice_for(engine("piper"), "af_heart", "fr").id, "piper-amy");
        assert_eq!(script_lang("नमस्ते दुनिया"), "hi");
        assert_eq!(script_lang("こんにちは"), "ja");
        assert_eq!(script_lang("你好世界"), "zh");
        assert_eq!(script_lang("Hello"), "");
        assert_eq!(lang_for("Bonjour", "fr"), "fr");
        // (the chosen one when it's here, else any that is, else none)
        let cfg = json!({"tts": {"engine": "kokoro"}});
        assert_eq!(usable_engine(&cfg, |e| e == "piper").map(|e| e.id), Some("piper"));
        assert_eq!(usable_engine(&cfg, |_| true).map(|e| e.id), Some("kokoro"));
        assert!(usable_engine(&cfg, |_| false).is_none());
        assert_eq!(speed(&json!({"tts": {"speed": 9}})), 1.5);
        assert_eq!(speed(&json!({})), 1.0);
    }

    fn ready(seq: u64) -> Ready {
        Ready { seq, wav: format!("{seq}.wav"), ms: 100, levels: vec![] }
    }

    #[test]
    fn sentences_play_in_order_and_barge_in_stops_at_once() {
        let mut s = Session::default();
        let (id, old) = s.begin("assistant", "voice", "", true);
        assert_eq!(old, None);
        assert_eq!(s.asked(3), vec![0, 1, 2]);
        // (the second comes first: it waits for the first)
        assert_eq!(s.made(id, 1, Some(ready(1))), None);
        assert_eq!(s.made(id, 0, Some(ready(0))).map(|r| r.seq), Some(0));
        // (one plays at a time)
        assert_eq!(s.made(id, 2, Some(ready(2))), None);
        assert_eq!(s.played(id, 0).map(|r| r.seq), Some(1));
        assert!(!s.all_said());
        assert_eq!(s.played(id, 1).map(|r| r.seq), Some(2));
        s.close_text();
        assert!(!s.all_said());
        assert_eq!(s.played(id, 2), None);
        assert!(s.all_said());

        // barge-in: a new question, Esc, talking: stopped, nothing more of it plays
        let (id, _) = s.begin("assistant", "voice", "", true);
        s.asked(2);
        assert!(s.made(id, 0, Some(ready(0))).is_some());
        assert_eq!(s.stop(Why::Talk), Some(id));
        assert!(!s.speaking());
        assert_eq!(s.made(id, 1, Some(ready(1))), None);
        assert_eq!(s.played(id, 0), None);
        // (a new one replaces the old: its id back, to cancel)
        let (a, _) = s.begin("sidebar:1", "", "", false);
        let (b, old) = s.begin("sidebar:2", "", "", false);
        assert_eq!(old, Some(a));
        assert!(s.is(b) && !s.is(a));
        assert_eq!(s.key(), "sidebar:2");
        // (one that couldn't be made is skipped)
        s.asked(2);
        assert_eq!(s.made(b, 0, None), None);
        assert_eq!(s.made(b, 1, Some(ready(1))).map(|r| r.seq), Some(1));
        // (a streaming player takes every piece whose turn has come, in order)
        let (c, _) = s.begin("assistant", "voice", "", true);
        s.asked(3);
        assert!(s.made_stream(c, 1, Some(ready(1))).is_empty());
        assert_eq!(s.made_stream(c, 0, Some(ready(0))).iter().map(|r| r.seq).collect::<Vec<_>>(), vec![0, 1]);
        assert_eq!(s.made_stream(c, 2, Some(ready(2))).iter().map(|r| r.seq).collect::<Vec<_>>(), vec![2]);
        s.close_text();
        assert!(s.all_said());
        assert_eq!(Why::from_word("esc"), Why::Escape);
        assert_eq!(Why::from_word("talk"), Why::Talk);
    }
}
