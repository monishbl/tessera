//! The assistant's answers read aloud (the tts agent's, 28 Nov; host
//! tts.rs says them): an answer to a question asked by voice is spoken as
//! it streams (only a voice one: never a typed one), and the card's Read
//! aloud reads any answer (Stop while it does). A new question, ✕, Esc or
//! the Stop of a request stop the speech at once.

use super::{Assistant, Stage};
use serde_json::json;
use tessera_core::host::Host;

/// What was last handed to the speech, so each change goes once
#[derive(Default)]
pub(super) struct Spoken {
    /// (publish() has only &self) the answer's id, how much of it was sent, all of it
    last: std::cell::RefCell<(String, usize, bool)>,
    /// the card's answer is being read now (tts.rs says: `assistant.spoken`)
    pub(super) speaking: bool,
}

impl Assistant {
    /// After each publish: the answer so far to the speech (only when it changed)
    pub(super) fn speak_stream(&self, h: &mut Host) {
        if !matches!(self.stage, Stage::Thinking | Stage::Answer) || self.answer.is_empty() || self.direct {
            return;
        }
        if !tessera_core::services::tts::by_voice(&self.source) {
            return;
        }
        let aid = format!("{}.{}", self.session, self.gen);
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
