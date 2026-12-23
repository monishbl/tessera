//! AI & Sidebar → Voice (28 Nov, Rust only): talking to Tessera and Read
//! aloud's voice. How you talk (the talk mode: tap, hold or "Hey Tessera";
//! the start and stop chimes) and the speech recognizer that hears you
//! (Parakeet or Moonshine, on this computer: host/desktop voice.rs and
//! voice_stt.rs, its state `voice.recognizer`; `voice.sttDownload`,
//! `sttRemove`, `sttRefresh`; voice2). Then the engine (Kokoro, Piper or
//! Kitten, each a model on this computer, run by sherpa-onnx's offline
//! TTS), the voice with a preview, the speed; when answers are spoken (to
//! voice questions only), the thinking tone, Conversation mode; and the
//! voices downloaded, each with its size, Download and Remove. What's here
//! comes from the host's speech (host/desktop tts.rs, its state `tts`); the
//! work is asked of it (`tts.preview`, `download`, `remove`, `refresh`).

use super::super::super::model::{btn, Ctx, Page, Row};
use serde_json::{json, Value};
use tessera_core::services::talk::{self, RECOGNIZERS};
use tessera_core::services::tts::{self as t, ENGINES};

const G: &str = "tts";

fn state(cx: &Ctx) -> Value {
    cx.shell.get::<tessera_core::services::bridge::ShellState>().map(|s| s.get("tts").clone()).unwrap_or(Value::Null)
}

/// The recognizer's part of the voice service's state
fn stt_state(cx: &Ctx) -> Value {
    cx.shell.get::<tessera_core::services::bridge::ShellState>().map(|s| s.get("voice")["recognizer"].clone()).unwrap_or(Value::Null)
}

/// The talk modes, as the choice shows them (talk::Mode's order)
pub const TALK_MODES: [(&str, &str, &str); 3] = [
    ("tap", "Tap to talk", "Tap Super+J or the mic and speak: it stops by itself when you do. Hold the key to talk for as long as you hold it."),
    ("hold", "Hold to talk", "Hold Super+J while you speak, and let go when you're done."),
    ("wake", "“Hey Tessera”", "Say “Hey Tessera”, then what you want. It listens for those words all the time, on this computer, and nothing is kept or sent; the microphone indicator shows. Super+J works too."),
];

/// The talk mode's choice (here, and in Keyboard → Voice commands): its
/// labels, the one chosen, its action, and what it does
pub fn talk_mode(cx: &mut Ctx) -> (Vec<String>, i32, String, String) {
    let m = talk::Mode::from_word(&cx.s("voice.talkMode")).word();
    let i = TALK_MODES.iter().position(|x| x.0 == m).unwrap_or(0);
    let labels: Vec<String> = TALK_MODES.iter().map(|x| x.1.to_string()).collect();
    let set = cx.pick("voice.talkMode", &TALK_MODES.iter().map(|x| x.0).collect::<Vec<_>>());
    // (its keys as they are now)
    let what = TALK_MODES[i].2.replace("Super+J", &super::super::input::keymap::said(cx, "voice", "SUPER J"));
    (labels, i as i32, set, what)
}

/// A recognizer's line: here or not, and its size
pub fn recognizer_line(r: &talk::Recognizer, here: bool, in_use: bool, busy: &str, words: &str, progress: f64) -> String {
    if busy == r.id || busy == format!("install+{}", r.id) {
        return format!("Downloading: {words} ({:.0}%)", progress * 100.0);
    }
    match (here, in_use) {
        (true, true) => format!("{}. In use", r.detail),
        (true, false) => format!("{}. On this computer", r.detail),
        _ => format!("{}. Download about {}", r.detail, size(r.download_mb)),
    }
}

/// "350 MB", "1.2 GB"
pub fn size(mb: u32) -> String {
    if mb >= 1000 {
        format!("{:.1} GB", mb as f64 / 1000.0)
    } else {
        format!("{mb} MB")
    }
}

/// The speed's words: "1.0×", "Slower (0.8×)"
pub fn speed_words(s: f32) -> String {
    let x = format!("{:.2}", s).trim_end_matches('0').trim_end_matches('.').to_string();
    let x = if x.contains('.') { x } else { format!("{x}.0") };
    if s < 0.95 {
        format!("Slower ({x}×)")
    } else if s > 1.05 {
        format!("Faster ({x}×)")
    } else {
        format!("Normal ({x}×)")
    }
}

/// A voice model's line: downloaded or not, and its size
pub fn model_line(e: &t::Engine, here: bool, busy: &str, words: &str, progress: f64) -> String {
    if busy == e.id {
        return format!("Downloading: {words} ({:.0}%)", progress * 100.0);
    }
    if here {
        format!("{}. On this computer, {}", e.detail, size(e.disk_mb))
    } else {
        format!("{}. Download about {}", e.detail, size(e.download_mb))
    }
}

pub fn page(cx: &mut Ctx, p: &mut Page) {
    p.title = "Voice".into();
    if !cx.local_b("tts.refreshed") {
        cx.local_set("tts.refreshed", true);
        cx.ask(G, "refresh", json!([]));
    }
    let st = state(cx);
    let runtime = st["runtime"].as_bool().unwrap_or(false);
    let models = st["models"].clone();
    let have = |id: &str| runtime && models[id].as_bool().unwrap_or(false);
    let busy = st["busy"].as_str().unwrap_or("").to_string();
    let words = st["words"].as_str().unwrap_or("").to_string();
    let progress = st["progress"].as_f64().unwrap_or(0.0);
    let error = st["error"].as_str().unwrap_or("").to_string();
    let previewing = st["key"].as_str() == Some("preview");

    let engine = t::engine(&cx.s("tts.engine"));
    let chosen = cx.s("tts.voice");
    let voice = t::voice_for(engine, &chosen, "");
    let ready = have(engine.id);

    // ── Set up: the chosen engine isn't here yet ──
    let dl_engine = engine.id;
    let get = cx.on(move |cx, _| cx.ask(G, "download", json!([dl_engine])));
    let installing = busy.starts_with("install");
    let g = p.group("");
    g.footer("Speech is made on this computer, a sentence at a time, so it starts at once. Nothing you hear is sent anywhere.");
    g.row(Row::new(format!("Download {}", engine.label))
        .visible(!ready)
        .icon("download-simple")
        .detail(if !error.is_empty() {
            error.clone()
        } else if installing {
            format!("Setting up the speech runtime: {words}")
        } else if busy == engine.id {
            format!("Downloading: {words} ({:.0}%)", progress * 100.0)
        } else if runtime {
            format!("About {}, once. Then answers can be read aloud.", size(engine.download_mb))
        } else {
            format!("The speech runtime (about 60 MB) and the voice (about {}), once. Then answers can be read aloud.", size(engine.download_mb))
        })
        .tone(if error.is_empty() { 0 } else { 2 })
        .buttons(vec![btn(if installing || busy == engine.id { "Downloading…" } else { "Download" }).primary().on(!busy.is_empty()).off(!busy.is_empty())], get));

    // ── Talking ──
    let rs = stt_state(cx);
    let stt_models = rs["models"].clone();
    let stt_busy = rs["busy"].as_str().unwrap_or("").to_string();
    let stt_words = rs["words"].as_str().unwrap_or("").to_string();
    let stt_progress = rs["progress"].as_f64().unwrap_or(0.0);
    let stt_error = rs["error"].as_str().unwrap_or("").to_string();
    let stt_ready = rs["ready"].as_str().unwrap_or("").to_string();
    let chimes = cx.b("voice.chimes");
    let flip_chimes = cx.toggle("voice.chimes");
    let (mlabels, mi, set_mode, what) = talk_mode(cx);
    let mode = Row::new("Talk mode").icon("microphone").detail(what).choice(&mlabels, mi, set_mode).width(200.0);
    let wake = talk::Mode::from_word(&cx.s("voice.talkMode")) == talk::Mode::Wake;
    let first = talk::recognizer(&cx.s("voice.recognizer")).id;
    let get_stt = cx.on(move |cx, _| cx.ask("voice", "sttDownload", json!([first])));
    p.group("Talking")
        .footer(format!("What you say is turned into text on this computer: nothing you say is sent anywhere or kept. Esc stops listening; pressing {k} while an answer is read aloud stops it and listens.", k = super::super::input::keymap::said(cx, "voice", "SUPER J")))
        .row(mode)
        .row(Row::new("Download speech recognition")
            .visible(stt_ready.is_empty())
            .icon("download-simple")
            .detail(if !stt_error.is_empty() {
                stt_error.clone()
            } else if stt_busy.starts_with("install") {
                format!("Setting up the speech runtime: {stt_words}")
            } else if !stt_busy.is_empty() {
                format!("Downloading: {stt_words} ({:.0}%)", stt_progress * 100.0)
            } else if wake {
                format!("“Hey Tessera” and the words shown as you speak need it: about {}, once", size(talk::recognizer(first).download_mb))
            } else {
                format!("Hears you better and shows your words as you speak: about {}, once. Until then, Dictation's model is used", size(talk::recognizer(first).download_mb))
            })
            .tone(if stt_error.is_empty() { 0 } else { 2 })
            .buttons(vec![btn(if stt_busy.is_empty() { "Download" } else { "Downloading…" }).primary().on(!stt_busy.is_empty()).off(!stt_busy.is_empty())], get_stt))
        .row(Row::new("Start and stop chimes").detail("A soft chime as the microphone goes live and another as it stops. Quiet while sound effects are off or a Focus is on").switch(chimes, flip_chimes));

    // ── The recognizers ──
    let labels: Vec<String> = RECOGNIZERS.iter().map(|r| r.label.to_string()).collect();
    let ri = RECOGNIZERS.iter().position(|r| r.id == first).unwrap_or(0) as i32;
    let set_rec = cx.pick("voice.recognizer", &RECOGNIZERS.iter().map(|r| r.id).collect::<Vec<_>>());
    let g = p.group("Speech recognition");
    g.footer("Each model runs on this computer with sherpa-onnx, with Silero's voice detection to hear when you stop and a small keyword spotter for “Hey Tessera”. Parakeet TDT is CC-BY-4.0 (NVIDIA); Moonshine is MIT (Useful Sensors).");
    g.row(Row::new("Recognizer").detail(talk::recognizer(first).detail).choice(&labels, ri, set_rec).width(200.0));
    for r in RECOGNIZERS.iter() {
        let here = stt_models[r.id].as_bool().unwrap_or(false);
        let id = r.id;
        let label = r.label;
        let act = cx.on(move |cx, _| {
            if here {
                if cx.confirmed(&format!("sttRemove:{id}"), format!("Press Remove again to remove {label}")) {
                    cx.ask("voice", "sttRemove", json!([id]));
                }
            } else {
                cx.ask("voice", "sttDownload", json!([id]));
            }
        });
        let mine = stt_busy == r.id || stt_busy == format!("install+{}", r.id);
        let b = if here { btn("Remove").danger().off(!stt_busy.is_empty()) } else { btn(if mine { "Downloading…" } else { "Download" }).icon("download-simple").on(mine).off(!stt_busy.is_empty()) };
        g.row(Row::new(r.label).detail(recognizer_line(r, here, stt_ready == r.id, &stt_busy, &stt_words, stt_progress)).buttons(vec![b], act));
    }

    // ── The voice ──
    let labels: Vec<String> = ENGINES.iter().map(|e| e.label.to_string()).collect();
    let ei = ENGINES.iter().position(|e| e.id == engine.id).unwrap_or(0) as i32;
    let set_engine = cx.pick("tts.engine", &ENGINES.iter().map(|e| e.id).collect::<Vec<_>>());
    let vlabels: Vec<String> = engine.voices.iter().map(|v| v.label.to_string()).collect();
    let vi = engine.voices.iter().position(|v| v.id == voice.id).unwrap_or(0) as i32;
    let set_voice = cx.pick_values("tts.voice", engine.voices.iter().map(|v| Value::from(v.id)).collect());
    let (pe, pv) = (engine.id, voice.id);
    let preview = cx.on(move |cx, _| {
        if previewing {
            cx.ask(G, "stop", json!(["button"]));
        } else {
            cx.ask(G, "preview", json!([pe, pv]));
        }
    });
    let speed = cx.f("tts.speed").clamp(0.7, 1.5);
    let set_speed = cx.num("tts.speed", 0.05);
    p.group("Voice")
        .footer("Kokoro sounds the most natural. Piper is the quickest on a slow computer. A translation is read in its own language's voice where Kokoro has one.")
        .row(Row::new("Engine").detail(engine.detail).choice(&labels, ei, set_engine).width(200.0))
        .row(Row::new("Voice").detail(if ready { "How answers sound" } else { "Download the voice to hear it" }).choice(&vlabels, vi, set_voice).width(240.0))
        .row(Row::new("Preview").icon("speaker-high").detail(format!("{}, {}", voice.label, speed_words(speed).to_lowercase())).buttons(vec![btn(if previewing { "Stop" } else { "Play" }).icon(if previewing { "stop" } else { "play" }).off(!ready)], preview))
        .row(Row::new("Speed").detail(speed_words(speed)).slider(speed, 0.7, 1.5, 0.05, set_speed).words("Slower", "Faster").width(240.0));

    // ── When it speaks ──
    let speak = cx.b("tts.speakAnswers");
    let flip_speak = cx.toggle("tts.speakAnswers");
    let conv = cx.b("tts.conversation");
    let flip_conv = cx.toggle("tts.conversation");
    let tone = cx.b("tts.thinkingTone");
    let flip_tone = cx.toggle("tts.thinkingTone");
    p.group("When it speaks")
        .footer("Every answer has Read aloud: in the sidebar, the assistant, Search, Circle to Search and text actions. Esc, ✕, a new question or starting to talk stops it at once.")
        .row(Row::new("Speak answers to voice questions").detail(format!("Asked with {k} or the wake word, the answer is read aloud. Typed questions never are.", k = super::super::input::keymap::said(cx, "voice", "SUPER J"))).switch(speak, flip_speak))
        .row(Row::new("Thinking tone").detail("While the answer is worked out, a quiet tone plays until it starts to speak").switch(tone, flip_tone).enabled(speak))
        .row(Row::new("Conversation mode").detail("After a spoken answer, it listens a moment for a follow-up").switch(conv, flip_conv).enabled(speak));

    // ── The voices on this computer ──
    let g = p.group("Voices on this computer");
    g.footer("Each engine's voices come in one download. Kokoro-82M and Kitten TTS are Apache 2.0; Piper's Amy voice is from the Mycroft Mimic 3 voices. The runtime is sherpa-onnx.");
    for e in ENGINES.iter() {
        let here = have(e.id);
        let id = e.id;
        let label = e.label;
        let free = size(e.disk_mb);
        let act = cx.on(move |cx, _| {
            if here {
                if cx.confirmed(&format!("ttsRemove:{id}"), format!("Press Remove again to remove {label} and free {free}")) {
                    cx.ask(G, "remove", json!([id]));
                }
            } else {
                cx.ask(G, "download", json!([id]));
            }
        });
        let b = if here { btn("Remove").danger().off(!busy.is_empty()) } else { btn(if busy == e.id { "Downloading…" } else { "Download" }).icon("download-simple").on(busy == e.id).off(!busy.is_empty()) };
        g.row(Row::new(e.label).detail(model_line(e, here, &busy, &words, progress)).buttons(vec![b], act));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes_and_speeds_in_words() {
        assert_eq!(size(350), "350 MB");
        assert_eq!(size(1200), "1.2 GB");
        assert_eq!(speed_words(1.0), "Normal (1.0×)");
        assert_eq!(speed_words(0.8), "Slower (0.8×)");
        assert_eq!(speed_words(1.25), "Faster (1.25×)");
        let k = t::engine("kokoro");
        assert!(model_line(k, false, "", "", 0.0).ends_with("Download about 350 MB"));
        assert!(model_line(k, true, "", "", 0.0).ends_with("On this computer, 385 MB"));
        assert_eq!(model_line(k, false, "kokoro", "10 of 350 MB", 0.03), "Downloading: 10 of 350 MB (3%)");
        let p = talk::recognizer("parakeet");
        assert!(recognizer_line(p, false, false, "", "", 0.0).ends_with("Download about 660 MB"));
        assert!(recognizer_line(p, true, true, "", "", 0.0).ends_with("In use"));
        assert_eq!(recognizer_line(p, false, false, "install+parakeet", "Setting up…", 0.0), "Downloading: Setting up… (0%)");
        // (every talk mode has its words, in talk::Mode's order)
        for (w, _, _) in TALK_MODES {
            assert_eq!(talk::Mode::from_word(w).word(), w);
        }
    }
}
