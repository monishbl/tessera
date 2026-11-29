//! AI & Sidebar → Assistant (the Rust shell's only; its own section until 28
//! Nov, `settings assistant` still opens it): the keys that ask it, the
//! model it answers with (Ollama's, on this computer; set up here or from
//! the island in one click; every model is on AI & Sidebar → Models), how
//! many tools a request may use, its light (the style and where it shows),
//! voice commands (the same part as Keyboard's), and whether it asks before
//! the AI sidebar's model is used when there's none here. What Ollama has
//! comes from the host's assistant (the shell's state `assistant.setup`);
//! setting it up is asked of it (`assistant.setup`, `pull`, `cancelPull`,
//! `refresh`).

use super::super::super::model::{btn, Ctx, Page, Row};
use super::super::ai::models::feature_row;
use serde_json::{json, Value};
use tessera_core::services::ai::ollama::{self, Feature};

const G: &str = "assistant";

fn state(cx: &Ctx) -> Value {
    cx.shell.get::<tessera_core::services::bridge::ShellState>().map(|s| s.get("assistant").clone()).unwrap_or(Value::Null)
}

/// The models list: those Ollama has
pub fn models(setup: &Value) -> Vec<String> {
    setup["models"].as_array().map(|l| l.iter().filter_map(|m| m.as_str().map(String::from)).collect()).unwrap_or_default()
}

/// A shortcut's keys as Keyboard shows them (`fallback` before the keymap is read)
fn keys_of(cx: &Ctx, id: &str, fallback: &str) -> String {
    let km = &cx.feed["input"]["keymap"];
    let Some(b) = km["binds"].as_array().and_then(|l| l.iter().find(|b| b["id"] == id)) else { return fallback.to_string() };
    let keys = b["keys"].as_str().unwrap_or("");
    if keys.is_empty() || b["disabled"].as_bool().unwrap_or(false) {
        return "Off".into();
    }
    let m = km["modKey"].as_str().filter(|s| !s.is_empty()).unwrap_or("SUPER");
    super::super::input::keymap::key_text(keys, m, &super::super::keys::style(&*cx.cfg))
}

pub fn page(cx: &mut Ctx, p: &mut Page) {
    p.title = "Assistant".into();
    // (what Ollama has, asked once as the page opens)
    if !cx.local_b("assistant.refreshed") {
        cx.local_set("assistant.refreshed", true);
        cx.ask(G, "refresh", json!([]));
    }
    let a = state(cx);
    let setup = &a["setup"];
    let has = setup["hasOllama"].as_bool().unwrap_or(false);
    let installing = setup["installing"].as_bool().unwrap_or(false);
    let pulling = setup["pulling"].as_str().unwrap_or("").to_string();
    let error = setup["error"].as_str().unwrap_or("").to_string();
    let words = setup["words"].as_str().unwrap_or("").to_string();
    let progress = setup["progress"].as_f64().unwrap_or(0.0);
    let label = setup["defaultLabel"].as_str().unwrap_or("Qwen 2.5 3B Instruct").to_string();
    let gb = setup["sizeGb"].as_f64().unwrap_or(1.9);
    let list = models(setup);

    let set_up = cx.on(|cx, _| cx.ask(G, "setup", json!([])));
    let stop = cx.on(|cx, _| cx.ask(G, "cancelPull", json!([])));
    let g = p.group("");
    g.footer("Simple commands run at once; anything else goes to the assistant, which answers in the island and can use a few safe tools: web search, timers, apps, spaces, volume and more. Closing an app or changing a setting asks first. Nothing you ask is kept once the island closes, unless you continue in the sidebar.");
    g.row(Row::new("Model on this computer")
        .visible(!has || list.is_empty())
        .detail(if !error.is_empty() {
            error.clone()
        } else if installing {
            "Installing Ollama…".to_string()
        } else if !pulling.is_empty() {
            format!("Downloading {pulling}: {words} ({:.0}%)", progress * 100.0)
        } else if has {
            format!("Download {label} (about {gb:.1} GB). It runs here: nothing you ask leaves this computer.")
        } else {
            format!("Install Ollama and download {label} (about {gb:.1} GB). It runs here: nothing you ask leaves this computer. Installing asks for your password once.")
        })
        .tone(if error.is_empty() { 0 } else { 2 })
        .buttons(
            vec![if pulling.is_empty() { btn(if installing { "Installing…" } else if has { "Download" } else { "Set up" }).icon("download-simple").primary().on(installing) } else { btn("Stop") }],
            if pulling.is_empty() { set_up } else { stop.clone() },
        ));
    if has && !list.is_empty() {
        g.row(feature_row(cx, Feature::Assistant));
        let downloading = !pulling.is_empty();
        let get = cx.on(|cx, _| cx.ask(G, "pull", json!([ollama::DEFAULT_MODEL])));
        g.row(Row::new(format!("Download {label}"))
            .visible(downloading || !list.iter().any(|m| m == ollama::DEFAULT_MODEL))
            .detail(if downloading { format!("{words} ({:.0}%)", progress * 100.0) } else { format!("About {gb:.1} GB, good with tools") })
            .buttons(vec![if downloading { btn("Stop") } else { btn("Download").icon("download-simple") }], if downloading { stop } else { get }));
    }
    g.row(Row::link("All models", "ai/models").icon("cpu").detail("Download and delete models, and choose one for each feature"));

    // ── How you ask ──
    let speak = keys_of(cx, "voice", "Super J");
    let typed = keys_of(cx, "assistant", "Super Shift J");
    let search = keys_of(cx, "spotlight", "Super Space");
    // (28 Nov: it always opens in the centre, where Search opens; its pin
    // button moves a conversation to the island. The island/centre choice is gone.)
    p.group("Asking")
        .row(Row::new("Hold Search").icon("magnifying-glass").detail(format!("Hold {search}: Search turns into the assistant. Tap it for Search")))
        .row(Row::new("Speak").icon("microphone").detail(format!("{speak}: hold while you speak, or tap to start and stop")))
        .row(Row::new("Type").icon("keyboard").detail(format!("{typed}, or Ask in Search. Pin a conversation to the island to keep it there")))
        .row(Row::link("Change the keys", "shortcuts").target("Ask the assistant (type)").icon("keyboard").detail("In Keyboard"));

    // ── Requests: how far one goes, and its light ──
    let steps = cx.i("assistant.maxSteps").clamp(1, 10) as f32;
    let set_steps = cx.num("assistant.maxSteps", 1.0);
    let light = match cx.s("assistant.light").as_str() {
        "island" => 1,
        "off" => 2,
        _ => 0,
    };
    let set_light = cx.pick("assistant.light", &["full", "island", "off"]);
    let glows = super::super::look::appearance::GLOWS;
    let glow = cx.s("circle.glow");
    let gi = glows.iter().position(|g| g.0 == glow).unwrap_or(0);
    let gp = cx.on(move |cx, a| {
        if let Some(g) = glows.get(a.i.max(0) as usize) {
            cx.set("circle.glow", g.0);
        }
    });
    let glow_names: Vec<String> = glows.iter().map(|g| g.1.to_string()).collect();
    let use_tools = cx.b("assistant.useTools");
    let flip_tools = cx.toggle("assistant.useTools");
    p.group("Requests")
        .row(Row::new("Let the assistant use tools").detail(if use_tools { "It opens apps and sites, changes settings, controls media, types for you and looks things up" } else { "Off: it only chats. Nothing is opened or changed, not even “open …” or “play”" }).switch(use_tools, flip_tools))
        .row(Row::new("Most tool calls per answer").detail(format!("At most {} tool call{} for one answer, then it answers with what it has", steps as i64, if steps as i64 == 1 { "" } else { "s" })).slider(steps, 1.0, 10.0, 1.0, set_steps).width(220.0).enabled(use_tools))
        .row(Row::new("Assistant light").detail(["Round the screen while it listens and thinks, and as Search turns into it", "Round the island while it listens and thinks", "Off: only Search's field lights as you hold Super+Space"][light as usize]).segmented(&["Full screen", "Island only", "Off"], light, set_light))
        .row(Row::new("Light style").detail(format!("{}. The same light as Circle to Search's", glows[gi].2)).choice(&glow_names, gi as i32, gp).width(220.0));

    // ── Voice commands: the same part as Keyboard's ──
    p.part(cx, "Voice commands", super::super::input::voice::voice);

    // ── With no model here ──
    let ask_cloud = !cx.b("assistant.cloudNoAsk");
    let flip = cx.toggle("assistant.cloudNoAsk");
    p.group("Without a model here")
        .footer("With no model on this computer, the AI sidebar's model can answer, without tools. Never for an app marked private.")
        .row(Row::new("Ask before sending").detail("“Send to <model>?” each time, before anything leaves this computer").switch(ask_cloud, flip))
        .row(Row::link("Privacy", "ai/privacy").icon("shield-check").detail("Private apps, and asking before the cloud for every feature"));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_models_ollama_has() {
        assert_eq!(models(&json!({"models": ["a", 3, "b"]})), vec!["a", "b"]);
        assert!(models(&Value::Null).is_empty());
    }
}
