//! "Send to <model>?": the one question before anything goes to a cloud
//! model (28 Nov: one implementation for every surface). Every feature
//! that may send off the computer asks here whether to ask (`needs_ask`),
//! says it in these words (`Prompt`), and keeps its "Don't ask again" in its
//! own setting (`Feature::no_ask_key`, off by default; the sidebar and
//! Search have none, so they ask every time). The words are the same on
//! every surface: the island's card, the sidebar's bar, Circle to Search's
//! line, text actions' page, the digest's card and captions.
//!
//! A model on this computer is never asked about (`leaves`), and nothing
//! from an app marked private is ever sent (private.rs), asked or not.

use super::models::Model;
use super::ollama;
use serde_json::{json, Value};

/// The features that may send to the cloud
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Feature {
    Assistant,
    Voice,
    Sidebar,
    Search,
    Circle,
    CircleTranslate,
    Captions,
    TextActions,
    Digest,
}

impl Feature {
    pub const ALL: [Feature; 9] = [Feature::Assistant, Feature::Voice, Feature::Sidebar, Feature::Search, Feature::Circle, Feature::CircleTranslate, Feature::Captions, Feature::TextActions, Feature::Digest];

    /// Its "Don't ask again" setting (None: it asks every time). The keys
    /// each feature had before, kept
    pub fn no_ask_key(self) -> Option<&'static str> {
        match self {
            Feature::Assistant => Some("assistant.cloudNoAsk"),
            Feature::Voice => Some("voice.cloudNoAsk"),
            Feature::Circle | Feature::CircleTranslate => Some("translate.noAskCircle"),
            Feature::Captions => Some("translate.noAskCaptions"),
            Feature::TextActions => Some("textActions.dontAskCloud"),
            Feature::Digest => Some("digest.dontAsk"),
            Feature::Sidebar | Feature::Search => None,
        }
    }

    /// As the "Don't ask again for …" line names it
    pub fn name(self) -> &'static str {
        match self {
            Feature::Assistant => "the assistant",
            Feature::Voice => "voice commands",
            Feature::Sidebar => "the sidebar",
            Feature::Search => "Search",
            Feature::Circle | Feature::CircleTranslate => "Circle to Search",
            Feature::Captions => "captions",
            Feature::TextActions => "text actions",
            Feature::Digest => "the digest",
        }
    }

    /// The feature an assistant request from `source` is (assist::Source's tags)
    pub fn of_source(source: &str) -> Feature {
        match super::assist::Source::from_tag(source) {
            super::assist::Source::Voice => Feature::Voice,
            super::assist::Source::Sidebar => Feature::Sidebar,
            super::assist::Source::Search => Feature::Search,
            super::assist::Source::Circle => Feature::Circle,
            super::assist::Source::TextActions => Feature::TextActions,
            _ => Feature::Assistant,
        }
    }

    /// Its "Don't ask again" is on
    pub fn dont_ask(self, cfg: &Value) -> bool {
        // (each read as it's written, so tools/rust-defaults.py sees their defaults)
        match self {
            Feature::Assistant => cfg["assistant"]["cloudNoAsk"].as_bool().unwrap_or(false),
            Feature::Voice => cfg["voice"]["cloudNoAsk"].as_bool().unwrap_or(false),
            Feature::Circle | Feature::CircleTranslate => cfg["translate"]["noAskCircle"].as_bool().unwrap_or(false),
            Feature::Captions => cfg["translate"]["noAskCaptions"].as_bool().unwrap_or(false),
            Feature::TextActions => cfg["textActions"]["dontAskCloud"].as_bool().unwrap_or(false),
            Feature::Digest => cfg["digest"]["dontAsk"].as_bool().unwrap_or(false),
            Feature::Sidebar | Feature::Search => false,
        }
    }
}

/// The model would take it off this computer (Ollama here, or an endpoint
/// on localhost, never asks)
pub fn leaves(m: &Model, ollama_url: &str) -> bool {
    m.configured() && !ollama::runs_here(m, ollama_url)
}

/// Ask before sending: it leaves the computer, the feature's "Don't ask
/// again" is off, and it wasn't said yes to already for this request
pub fn needs_ask(cfg: &Value, f: Feature, m: &Model, said_yes: bool) -> bool {
    leaves(m, &ollama::base(cfg)) && !f.dont_ask(cfg) && !said_yes
}

/// The same for something that isn't a model (Google Translate's web service)
pub fn needs_ask_web(cfg: &Value, f: Feature, said_yes: bool) -> bool {
    !f.dont_ask(cfg) && !said_yes
}

/// The question, the same words everywhere
#[derive(Clone, Debug, PartialEq)]
pub struct Prompt {
    /// "Send to Claude?"
    pub title: String,
    /// what goes, in a line ("" none)
    pub detail: String,
    pub send: &'static str,
    pub not_now: &'static str,
    /// "Don't ask again for the assistant" ("" the feature has no such setting)
    pub never: String,
}

impl Prompt {
    pub fn to_json(&self) -> Value {
        json!({"title": self.title, "detail": self.detail, "send": self.send, "notNow": self.not_now, "never": self.never})
    }
}

/// "Send to <model>?"
pub fn question(name: &str) -> String {
    format!("Send to {name}?")
}

/// The prompt for `f` sending to `name`; `detail` what goes
pub fn prompt(f: Feature, name: &str, detail: &str) -> Prompt {
    Prompt {
        title: question(name),
        detail: detail.to_string(),
        send: "Send",
        not_now: "Not now",
        never: if f.no_ask_key().is_some() { format!("Don't ask again for {}", f.name()) } else { String::new() },
    }
}

/// "Don't ask again" chosen: what to write (none when the feature has no setting)
pub fn never_write(f: Feature) -> Option<(&'static str, Value)> {
    f.no_ask_key().map(|k| (k, json!(true)))
}

/// The prompt as an island card (the island's custom alert: its title, line,
/// Send and Not now, and "Don't ask again" in its menu)
pub fn island_card(p: &Prompt, color: &str) -> Value {
    let mut c = json!({"kind": "custom", "icon": "sparkle", "title": p.title, "subtitle": p.detail, "color": color, "action": p.send, "action2": p.not_now});
    if !p.never.is_empty() {
        c["more"] = json!([{"text": p.never}]);
    }
    c
}

/// What the answer card says when Not now was chosen
pub const NOT_SENT: &str = "Nothing was sent.";

#[cfg(test)]
mod tests {
    use super::*;
    use crate::services::ai::models;

    fn claude() -> Model {
        models::normalize(&json!({"provider": "anthropic", "id": "claude-x", "name": "Claude"}))
    }

    #[test]
    fn only_what_leaves_is_asked_about() {
        let cfg = json!({});
        assert!(needs_ask(&cfg, Feature::Sidebar, &claude(), false));
        // (said yes for this request: not again)
        assert!(!needs_ask(&cfg, Feature::Sidebar, &claude(), true));
        // (a model on this computer, or none at all: never)
        assert!(!needs_ask(&cfg, Feature::Assistant, &ollama::as_model("qwen2.5:3b"), false));
        assert!(!needs_ask(&cfg, Feature::Assistant, &Model::none(), false));
        let lan = models::normalize(&json!({"provider": "custom", "id": "x", "endpoint": "http://192.168.1.5:8080/v1", "auth": "none"}));
        assert!(needs_ask(&cfg, Feature::Assistant, &lan, false));
        assert!(needs_ask_web(&cfg, Feature::CircleTranslate, false));
    }

    #[test]
    fn each_feature_keeps_its_own_dont_ask() {
        // (the keys each feature had before)
        assert_eq!(Feature::Assistant.no_ask_key(), Some("assistant.cloudNoAsk"));
        assert_eq!(Feature::Voice.no_ask_key(), Some("voice.cloudNoAsk"));
        assert_eq!(Feature::TextActions.no_ask_key(), Some("textActions.dontAskCloud"));
        assert_eq!(Feature::Digest.no_ask_key(), Some("digest.dontAsk"));
        assert_eq!(Feature::Captions.no_ask_key(), Some("translate.noAskCaptions"));
        assert_eq!(Feature::Sidebar.no_ask_key(), None);
        let cfg = json!({"assistant": {"cloudNoAsk": true}, "voice": {"cloudNoAsk": false}});
        assert!(!needs_ask(&cfg, Feature::Assistant, &claude(), false));
        assert!(needs_ask(&cfg, Feature::Voice, &claude(), false));
        // (the sidebar and Search have none: off, always asked)
        assert!(needs_ask(&json!({"sidebar": {"cloudNoAsk": true}}), Feature::Sidebar, &claude(), false));
        assert_eq!(never_write(Feature::Digest), Some(("digest.dontAsk", json!(true))));
        assert_eq!(never_write(Feature::Search), None);
        assert_eq!(Feature::of_source("voice"), Feature::Voice);
        assert_eq!(Feature::of_source("sidebar"), Feature::Sidebar);
        assert_eq!(Feature::of_source("keys"), Feature::Assistant);
    }

    #[test]
    fn the_same_words_everywhere() {
        let p = prompt(Feature::Assistant, "Claude", "");
        assert_eq!((p.title.as_str(), p.send, p.not_now, p.never.as_str()), ("Send to Claude?", "Send", "Not now", "Don't ask again for the assistant"));
        assert_eq!(prompt(Feature::Sidebar, "Claude", "").never, "");
        let c = island_card(&prompt(Feature::Digest, "Gemini", "3 notifications"), "#fff");
        assert_eq!((c["title"].as_str(), c["action"].as_str(), c["action2"].as_str()), (Some("Send to Gemini?"), Some("Send"), Some("Not now")));
        assert_eq!(c["more"][0]["text"], "Don't ask again for the digest");
        assert!(island_card(&prompt(Feature::Search, "x", ""), "").get("more").is_none());
        assert_eq!(p.to_json()["notNow"], "Not now");
    }
}
