//! The "ai" page group (28 Nov, Rust only: the user asked for one place
//! for everything AI): AI & Sidebar's overview, and its pages
//!   - Models (models.rs): Ollama here, its models, downloads, which model
//!     each feature uses, and the cloud models (accounts/ai.rs's form);
//!   - Assistant (accounts/assistant.rs): its keys, steps, light and voice;
//!   - Privacy (privacy.rs): the private apps, and each feature's "Ask
//!     before sending to a cloud model" together;
//!   - Sidebar (accounts/ai.rs's sidebar_page): how it answers, chat
//!     history, GIFs and the sidebar's tabs;
//!   - Writing & translation (writing.rs): text actions and Live Translate;
//!   - Circle to Search (circle.rs): its AI parts (the edge light is
//!     Appearance's, linked);
//!   - Voice (voice.rs): Read aloud's engine, voice, speed, when answers
//!     are spoken, and the voices downloaded (host tts.rs).
//! The digest stays under Notifications (people look for it there), linked
//! from here; its private apps and model are here.
//! What Ollama is doing comes from the host's assistant (its state
//! `assistant.setup`); the accounts' feed (`cx.feed["accounts"]["ai"]`)
//! says which cloud models have a key.

pub mod circle;
pub mod models;
pub mod privacy;
pub mod voice;
pub mod writing;

use super::super::model::{Ctx, Page, Row};
use serde_json::{json, Value};

/// Build `page` if it's one of this group's; false when it isn't
pub fn build(page: &str, cx: &mut Ctx, p: &mut Page) -> bool {
    match page {
        "ai" => overview(cx, p),
        "ai/models" => models::page(cx, p),
        "ai/assistant" => super::accounts::assistant::page(cx, p),
        "ai/privacy" => privacy::page(cx, p),
        "ai/sidebar" => super::accounts::ai::sidebar_page(cx, p),
        "ai/writing" => writing::page(cx, p),
        "ai/circle" => circle::page(cx, p),
        "ai/voice" => voice::page(cx, p),
        _ => return false,
    }
    true
}

/// What the host's assistant says Ollama is doing (its state `assistant.setup`)
pub fn setup(cx: &Ctx) -> Value {
    cx.shell.get::<tessera_core::services::bridge::ShellState>().map(|s| s.get("assistant")["setup"].clone()).unwrap_or(Value::Null)
}

/// The Models link's line: Ollama, its models, the default
pub fn models_line(setup: &Value, default: &str, cloud: usize) -> String {
    let n = setup["models"].as_array().map_or(0, |l| l.len());
    let cloud = match cloud {
        0 => String::new(),
        1 => ", 1 cloud model".into(),
        c => format!(", {c} cloud models"),
    };
    if setup["running"].as_bool().unwrap_or(false) {
        let here = match n {
            0 => "No models on this computer yet".to_string(),
            1 => "1 model on this computer".to_string(),
            n => format!("{n} models on this computer"),
        };
        let d = if n > 0 && !default.is_empty() { format!(", {default} by default") } else { String::new() };
        format!("{here}{d}{cloud}")
    } else if setup["hasOllama"].as_bool().unwrap_or(false) {
        format!("Ollama is installed, not running{cloud}")
    } else {
        format!("Set up a model on this computer, or add a cloud model{cloud}")
    }
}

fn overview(cx: &mut Ctx, p: &mut Page) {
    if !cx.local_b("ai.overview.asked") {
        cx.local_set("ai.overview.asked", true);
        cx.ask("assistant", "refresh", json!([]));
    }
    let st = setup(cx);
    let cloud = tessera_core::services::ai::models::read(&cx.get("ai.models")).iter().filter(|m| m.provider != "ollama").count();
    let private = cx.list("ai.privateApps").len();
    let line = models_line(&st, &cx.s(tessera_core::services::ai::ollama::DEFAULT_KEY), cloud);
    p.group("")
        .footer("Local first: a model on this computer is used whenever there's one, and nothing leaves the computer then. A cloud model is used only after asking, and never for an app marked private.")
        .row(Row::link("Models", "ai/models").icon("cpu").detail(line))
        .row(Row::link("Assistant", "ai/assistant").icon("chat-circle-dots").detail("Ask by voice or typing: its keys, tools, light and voice commands"))
        .row(Row::link("Privacy", "ai/privacy").icon("shield-check").detail(match private {
            0 => "Private apps and asking before the cloud. Password managers are always private".to_string(),
            1 => "1 private app, and password managers. Asking before the cloud".to_string(),
            n => format!("{n} private apps, and password managers. Asking before the cloud"),
        }))
        .row(Row::link("Sidebar", "ai/sidebar").icon("sidebar-simple").detail("How it answers, chat history, GIFs and the sidebar's tabs"))
        .row(Row::link("Writing & translation", "ai/writing").icon("translate").detail("Text actions on a selection, and Live Translate"))
        .row(Row::link("Circle to Search", "ai/circle").icon("selection").detail("Searching and translating what you circle"))
        .row(Row::link("Voice", "ai/voice").icon("speaker-high").detail("Read aloud: its voice and speed, and spoken answers to voice questions"))
        .row(Row::link("Notification digest", "notifications/digest").icon("bell").detail("Quiet notifications summed up, in Notifications"));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_models_line() {
        assert_eq!(models_line(&Value::Null, "", 0), "Set up a model on this computer, or add a cloud model");
        assert_eq!(models_line(&json!({"hasOllama": true}), "", 2), "Ollama is installed, not running, 2 cloud models");
        assert_eq!(models_line(&json!({"running": true, "models": []}), "x", 0), "No models on this computer yet");
        assert_eq!(models_line(&json!({"running": true, "models": ["a", "b"]}), "a", 1), "2 models on this computer, a by default, 1 cloud model");
    }
}
