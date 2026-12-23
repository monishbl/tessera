//! The assistant's answers read aloud (the tts agent's, 28 Nov; host
//! tts.rs says them): an answer to a question asked by voice is spoken as
//! it streams (only a voice one: never a typed one), and the card's Read
//! aloud reads any answer (Stop while it does). A new question, ✕, Esc or
//! the Stop of a request stop the speech at once.
//!
//! Speed (round 2): a voice question's speech begins as it's asked
//! (`tts.expect`: the player starts; no spoken filler, a quiet thinking tone
//! until the first words, voice2), its
//! turns tell the model to answer in one to three spoken sentences
//! (`voice_note`, just before the question so the cached prompt's start
//! stays the same) and cap the answer's length (`voice_options`).

use super::{Assistant, Stage};
use serde_json::{json, Value};
use tessera_core::host::Host;
use tessera_core::services::tts;

/// What was last handed to the speech, so each change goes once
#[derive(Default)]
pub(super) struct Spoken {
    /// (publish() has only &self) the answer's id, how much of it was sent, all of it
    last: std::cell::RefCell<(String, usize, bool)>,
    /// the card's answer is being read now (tts.rs says: `assistant.spoken`)
    pub(super) speaking: bool,
}

/// The note before a voice question: answer short and plain, to be heard
pub(super) fn voice_note(source: &str) -> Option<Value> {
    tts::by_voice(source).then(|| json!({"role": "system", "content": tts::VOICE_NOTE}))
}

/// A voice question's options for Ollama: its answer's length capped
pub(super) fn voice_options(source: &str) -> Value {
    if tts::by_voice(source) {
        json!({"num_predict": tts::VOICE_MOST_TOKENS})
    } else {
        Value::Null
    }
}

impl Assistant {
    /// After each publish: the answer so far to the speech (only when it changed)
    pub(super) fn speak_stream(&self, h: &mut Host) {
        if !tts::by_voice(&self.source) {
            return;
        }
        let aid = format!("{}.{}", self.session, self.gen);
        // (no spoken answer is coming: an error, a question back, setting up)
        if matches!(self.stage, Stage::Error | Stage::Confirm | Stage::Consent | Stage::Setup) {
            let mut last = self.spoken.last.borrow_mut();
            if last.0 != format!("{aid}!") {
                *last = (format!("{aid}!"), 0, true);
                h.ask("tts.drop", json!(["assistant"]));
            }
            return;
        }
        if !matches!(self.stage, Stage::Thinking | Stage::Answer) || self.answer.is_empty() || self.direct {
            return;
        }
        let done = self.stage == Stage::Answer;
        let mut last = self.spoken.last.borrow_mut();
        if last.0 != aid {
            *last = (aid.clone(), 0, false);
        }
        if last.2 || (last.1 == self.answer.len() && !done) {
            return;
        }
        last.1 = self.answer.len();
        last.2 = done;
        h.ask("tts.stream", json!(["assistant", aid, self.answer, done, self.source, ""]));
    }

    /// Stopped: what's on the card stays unread (its new id read the part
    /// answer from its start again, or said "Stopped.", 24 Dec)
    pub(super) fn stay_quiet(&self) {
        *self.spoken.last.borrow_mut() = (format!("{}.{}", self.session, self.gen), 0, true);
    }

    /// A question asked by voice: its speech begins now (tts.rs decides)
    pub(super) fn expect_speech(&mut self, h: &mut Host, source: &str) {
        if tts::by_voice(source) {
            h.ask("tts.expect", json!(["assistant", source]));
        }
    }

    /// The card's Read aloud / Stop
    pub(super) fn read_aloud(&mut self, h: &mut Host) {
        if !self.answer.is_empty() {
            h.ask("tts.toggle", json!(["assistant", self.answer, self.source, ""]));
        }
    }

    /// Speech stops now: a new question, ✕, Esc, Stop (whatever is being
    /// read, the sidebar's too)
    pub(super) fn hush(&mut self, h: &mut Host, why: &str) {
        h.ask("tts.stop", json!([why]));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn voice_turns_are_short_and_plain() {
        assert!(voice_note("voice").unwrap()["content"].as_str().unwrap().contains("one to three"));
        assert!(voice_note("keys").is_none() && voice_note("island").is_none());
        assert_eq!(voice_options("voice")["num_predict"], json!(200));
        assert!(voice_options("island").is_null());
    }
}
