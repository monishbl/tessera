//! Assistant (the Rust shell's only): the model it answers with (Ollama's,
//! on this computer; set up here or from the island in one click), how many
//! tools a request may use, its light, and whether it asks before the AI
//! sidebar's model is used when there's none here. What Ollama has comes
//! from the host's assistant (the shell's state `assistant.setup`); setting
//! it up is asked of it (`assistant.setup`, `pull`, `cancelPull`, `useModel`,
//! `refresh`).

use super::super::super::model::{btn, Ctx, Page, Row};
use serde_json::{json, Value};

const G: &str = "assistant";

fn state(cx: &Ctx) -> Value {
    cx.shell.get::<tessera_core::services::bridge::ShellState>().map(|s| s.get("assistant").clone()).unwrap_or(Value::Null)
}

/// The models list: those Ollama has, the chosen one first if it's there
pub fn models(setup: &Value) -> Vec<String> {
    setup["models"].as_array().map(|l| l.iter().filter_map(|m| m.as_str().map(String::from)).collect()).unwrap_or_default()
}

/// The row of the chosen one ("" or a name not there: the default when it's there, else the first)
pub fn chosen_index(list: &[String], chosen: &str) -> i32 {
    let with_latest = if chosen.contains(':') { chosen.to_string() } else { format!("{chosen}:latest") };
    list.iter()
        .position(|m| !chosen.is_empty() && (*m == chosen || *m == with_latest))
        .or_else(|| list.iter().position(|m| m == tessera_core::services::ai::ollama::DEFAULT_MODEL))
        .unwrap_or(0) as i32
}

pub fn page(cx: &mut Ctx, p: &mut Page) {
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
    g.footer("Hold Super+J and speak, or press Super+Shift+J and type, or press Ask in the island (or hold the island). Simple commands run at once; anything else goes to the assistant, which answers in the island and can use a few safe tools: web search, timers, apps, spaces, volume and more. Closing an app or changing a setting asks first. Nothing you ask is kept once the island closes, unless you continue in the sidebar.");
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
        let names: Vec<String> = list.clone();
        let idx = chosen_index(&list, &cx.s("assistant.model"));
        let pick = cx.on(move |cx, arg| {
            if let Some(n) = names.get(arg.i.max(0) as usize) {
                cx.set("assistant.model", n.clone());
            }
        });
        g.row(Row::new("Model").detail("Any model in Ollama that can use tools. Small ones answer fastest.").choice(&list, idx, pick).width(220.0));
        let downloading = !pulling.is_empty();
        let get = cx.on(|cx, _| cx.ask(G, "pull", json!([tessera_core::services::ai::ollama::DEFAULT_MODEL])));
        g.row(Row::new(format!("Download {label}"))
            .visible(downloading || !list.iter().any(|m| m == tessera_core::services::ai::ollama::DEFAULT_MODEL))
            .detail(if downloading { format!("{words} ({:.0}%)", progress * 100.0) } else { format!("About {gb:.1} GB, good with tools") })
            .buttons(vec![if downloading { btn("Stop") } else { btn("Download").icon("download-simple") }], if downloading { stop } else { get }));
    }

    let steps = cx.i("assistant.maxSteps").clamp(1, 10) as f32;
    let set_steps = cx.num("assistant.maxSteps", 1.0);
    let light = if cx.s("assistant.light") == "island" { 1 } else { 0 };
    let set_light = cx.pick("assistant.light", &["full", "island"]);
    p.group("Requests")
        .row(Row::new("Steps per request").detail(format!("At most {} tool{} for one request, then it answers with what it has", steps as i64, if steps as i64 == 1 { "" } else { "s" })).slider(steps, 1.0, 10.0, 1.0, set_steps).width(220.0))
        .row(Row::new("Assistant light").detail("The edge light of Circle to Search (Appearance → Circle to Search → Edge light), round the screen or round the island while it listens and thinks").segmented(&["Full screen", "Island only"], light, set_light));

    let ask_cloud = !cx.b("assistant.cloudNoAsk");
    let flip = cx.toggle("assistant.cloudNoAsk");
    p.group("Without a model here")
        .footer("With no model on this computer, the AI sidebar's model (Settings → AI & Sidebar) can answer, without tools.")
        .row(Row::new("Ask before sending").detail("“Send to <model>?” each time, before anything leaves this computer").switch(ask_cloud, flip));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_chosen_model() {
        let l: Vec<String> = ["llama3.2:latest", "qwen2.5:3b"].iter().map(|s| s.to_string()).collect();
        assert_eq!(chosen_index(&l, "llama3.2"), 0);
        assert_eq!(chosen_index(&l, "qwen2.5:3b"), 1);
        // (none chosen, or one not there: the default)
        assert_eq!(chosen_index(&l, ""), 1);
        assert_eq!(chosen_index(&l, "mistral"), 1);
        assert_eq!(chosen_index(&l[..1], ""), 0);
        assert_eq!(models(&json!({"models": ["a", 3, "b"]})), vec!["a", "b"]);
    }
}
