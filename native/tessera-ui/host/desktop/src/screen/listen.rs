//! `tessera-ui --listen DIR`: speech to text with TinyASR (vendor/tinyasr),
//! as a program of its own, so nothing in it can take the shell down. DIR has
//! silero_vad.onnx (where the speech is) and tinylid.bin (which language).
//! A line in, a line out, until its input ends (dictate.py asks once per
//! recording; captions.py keeps one going):
//!   {"wav": path, "langs": {"en": "…/en-ru-uk.tzf", …}}
//!   {"ok": true, "text": "…", "lang": "en"} or {"ok": false, "error": "…"}
//! One language in `langs`: that's the one spoken. Several: it hears which.
//! The recording is 16 kHz mono (16-bit or float); it's the caller's to delete.

use serde_json::{json, Value};
use std::collections::HashMap;
use std::io::{BufRead, Write};
use std::path::Path;
use tinyasr::{lid, Models, Transcription};

/// Hypotheses kept in the search (tinyasr's own choice for files)
const BEAM: usize = 4;

/// The samples of a WAV file: 16 kHz mono, 16-bit or float. A recorder that
/// was stopped may leave the sizes in its header unset: what's there is read
pub fn samples(b: &[u8]) -> Result<Vec<f32>, &'static str> {
    if b.len() < 12 || &b[..4] != b"RIFF" || &b[8..12] != b"WAVE" {
        return Err("not a WAV file");
    }
    let (mut i, mut float) = (12, false);
    while i + 8 <= b.len() {
        let n = u32::from_le_bytes([b[i + 4], b[i + 5], b[i + 6], b[i + 7]]) as usize;
        let body = &b[i + 8..i.saturating_add(8).saturating_add(n).min(b.len())];
        match &b[i..i + 4] {
            b"fmt " if body.len() >= 16 => {
                let at = |k: usize| u16::from_le_bytes([body[k], body[k + 1]]);
                let rate = u32::from_le_bytes([body[4], body[5], body[6], body[7]]);
                float = match (at(0), at(14)) {
                    (3, 32) => true,
                    // (0xfffe: the long header some recorders write)
                    (0xfffe, 32) => true,
                    (1 | 0xfffe, 16) => false,
                    _ => return Err("not 16-bit or float sound"),
                };
                if at(2) != 1 || rate != 16_000 {
                    return Err("not 16 kHz mono");
                }
            }
            b"data" => {
                let body = if n == 0 { &b[i + 8..] } else { body };
                return Ok(if float {
                    body.chunks_exact(4).map(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]])).collect()
                } else {
                    body.chunks_exact(2).map(|c| i16::from_le_bytes([c[0], c[1]]) as f32 / 32768.0).collect()
                });
            }
            _ => {}
        }
        i = i.saturating_add(8 + n + (n & 1));
    }
    Err("no sound in the file")
}

/// Words as a line of text: a space between them, but for the ones written
/// onto the last (Chinese, Khmer)
pub fn line<'a>(words: impl Iterator<Item = (&'a str, bool)>) -> String {
    let mut out = String::new();
    for (w, join) in words {
        if !out.is_empty() && !join {
            out.push(' ');
        }
        out.push_str(w);
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

struct Listener {
    dir: String,
    threads: usize,
    models: HashMap<String, Models>,
    ears: Option<lid::Model>,
}

impl Listener {
    /// Which of `langs` is spoken (None: nobody speaks)
    fn which(&mut self, sound: &[f32], langs: &[&str]) -> Result<Option<String>, String> {
        if self.ears.is_none() {
            let mut m = lid::Model::from_file(Path::new(&self.dir).join("tinylid.bin"))?;
            let vad = std::fs::read(Path::new(&self.dir).join("silero_vad.onnx")).map_err(|e| e.to_string())?;
            m.set_vad(&vad)?;
            m.set_threads(self.threads);
            self.ears = Some(m);
        }
        Ok(self.ears.as_ref().and_then(|m| m.detect(sound, langs)).map(|(l, _)| l))
    }

    fn hear(&mut self, ask: &Value) -> Result<(String, String), String> {
        let wav = ask["wav"].as_str().ok_or("no recording")?;
        let sound = samples(&std::fs::read(wav).map_err(|e| e.to_string())?)?;
        let langs: Vec<(&str, &str)> = ask["langs"].as_object().map(|o| o.iter().filter_map(|(k, v)| Some((k.as_str(), v.as_str()?))).collect()).unwrap_or_default();
        let lang = match langs.as_slice() {
            [] => return Err("no speech model".into()),
            [one] => one.0.to_string(),
            many => match self.which(&sound, &many.iter().map(|l| l.0).collect::<Vec<_>>())? {
                Some(l) => l,
                None => return Ok((String::new(), String::new())),
            },
        };
        // (it may answer with a variant: "ku-Sorani" for "ku")
        let plain = lang.split(['-', '_']).next().unwrap_or("");
        let file = langs.iter().find(|l| l.0 == lang).or_else(|| langs.iter().find(|l| l.0 == plain)).map(|l| l.1).ok_or("no speech model")?;
        if !self.models.contains_key(file) {
            let mut m = Models::load_file(file, Path::new(&self.dir).join("silero_vad.onnx"))?;
            m.set_threads(self.threads);
            self.models.insert(file.to_string(), m);
        }
        let mut t = Transcription::new(&self.models[file], &lang, BEAM)?;
        t.push(&sound);
        t.finish();
        let mut words = Vec::new();
        while let Some(piece) = t.next() {
            words.extend(piece.into_iter().map(|w| (w.text, w.join)));
        }
        Ok((line(words.iter().map(|w| (w.0.as_str(), w.1))), lang))
    }
}

pub fn main(dir: Option<&String>) -> i32 {
    let Some(dir) = dir else {
        eprintln!("tessera-ui --listen DIR");
        return 2;
    };
    // (past four threads its steps wait for each other more than they gain)
    let threads = std::thread::available_parallelism().map_or(1, |n| n.get()).clamp(1, 4);
    let mut l = Listener { dir: dir.clone(), threads, models: HashMap::new(), ears: None };
    for ask in std::io::stdin().lock().lines().map_while(Result::ok) {
        if ask.trim().is_empty() {
            continue;
        }
        let said = match serde_json::from_str::<Value>(&ask).map_err(|e| e.to_string()).and_then(|a| l.hear(&a)) {
            Ok((text, lang)) => json!({"ok": true, "text": text, "lang": lang}),
            Err(e) => json!({"ok": false, "text": "", "error": e}),
        };
        let mut out = std::io::stdout().lock();
        if writeln!(out, "{said}").and_then(|_| out.flush()).is_err() {
            return 0; // (nobody listens any more)
        }
    }
    0
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wav(format: u16, bits: u16, channels: u16, rate: u32, data: &[u8], said: u32) -> Vec<u8> {
        let mut b = b"RIFF\0\0\0\0WAVEfmt ".to_vec();
        b.extend(16u32.to_le_bytes());
        b.extend(format.to_le_bytes());
        b.extend(channels.to_le_bytes());
        b.extend(rate.to_le_bytes());
        b.extend(0u32.to_le_bytes());
        b.extend(0u16.to_le_bytes());
        b.extend(bits.to_le_bytes());
        b.extend(b"data");
        b.extend(said.to_le_bytes());
        b.extend(data);
        b
    }

    #[test]
    fn recordings_are_read_whole_whatever_their_header_says() {
        let half = 16384i16.to_le_bytes();
        let two = [half, half].concat();
        assert_eq!(samples(&wav(1, 16, 1, 16_000, &two, 4)), Ok(vec![0.5, 0.5]));
        // (stopped before the sizes were written: unset, or as large as can be)
        assert_eq!(samples(&wav(1, 16, 1, 16_000, &two, 0)), Ok(vec![0.5, 0.5]));
        assert_eq!(samples(&wav(1, 16, 1, 16_000, &two, u32::MAX)), Ok(vec![0.5, 0.5]));
        assert_eq!(samples(&wav(3, 32, 1, 16_000, &0.25f32.to_le_bytes(), 4)), Ok(vec![0.25]));
    }

    #[test]
    fn other_sound_is_refused_not_misheard() {
        assert!(samples(&wav(1, 16, 2, 16_000, &[0; 4], 4)).is_err());
        assert!(samples(&wav(1, 16, 1, 48_000, &[0; 4], 4)).is_err());
        assert!(samples(b"hello").is_err());
        assert!(samples(b"RIFF\0\0\0\0WAVEfmt ").is_err());
    }

    #[test]
    fn words_become_a_line() {
        assert_eq!(line([("Send", false), ("it.", false)].into_iter()), "Send it.");
        assert_eq!(line([("你", false), ("好", true)].into_iter()), "你好");
        assert_eq!(line(std::iter::empty()), "");
    }
}
