//! AI & Sidebar → Models (Rust only, 28 Nov): every model Tessera can use in
//! one place.
//!   - On this computer: whether Ollama is installed and running (Install
//!     through the system's packages with the password dialog, Start, Stop),
//!     the models it has with their size, family, parameters, quantisation
//!     and whether they can use tools (/api/tags and /api/show, read off the
//!     UI thread: core ollama.rs's `inventory`), Delete (asks again first)
//!     and Use this model;
//!   - The model (28 Nov, the one registry: core registry.rs): one choice,
//!     `ai.model`, for every surface (the sidebar, Search, the assistant,
//!     voice, Circle to Search), the models on this computer first, then the
//!     cloud ones; "Automatic" picks a local one when there is one. Text
//!     actions, Live Translate and the digest may still have their own
//!     (core ollama.rs's `Feature`, `preferred`);
//!   - Download a model: good small ones with their size and what they're
//!     good for, how each fits this computer's memory and disk, the
//!     download's progress and Cancel; or any model by name;
//!   - Cloud models: your models and the form that adds one (accounts/ai.rs).
//! Installing, starting, stopping, downloading and deleting are the host's
//! assistant's (`cx.ask("assistant", …)`: install, serve, stopServe, pull,
//! cancelPull, delete), so a download goes on with Settings closed and the
//! island shows it too; what it's doing is its state `assistant.setup`.

use super::super::super::model::{btn, Ctx, Page, Row};
use super::super::accounts::field;
use super::setup;
use serde_json::{json, Value};
use tessera_core::services::ai::ollama::{self, Feature, Fit, Offer};
use tessera_core::services::ai::registry;

const G: &str = "assistant";

/// "1.9 GB", "274 MB"
pub fn size(bytes: u64) -> String {
    if bytes >= 1_000_000_000 {
        format!("{:.1} GB", bytes as f64 / 1e9)
    } else if bytes > 0 {
        format!("{} MB", (bytes as f64 / 1e6).round() as u64)
    } else {
        String::new()
    }
}

/// A pulled model's line: "1.9 GB · qwen2 · 3.1B · Q4_K_M · uses tools"
pub fn details(m: &Value) -> String {
    let mut parts: Vec<String> = Vec::new();
    let s = size(m["bytes"].as_u64().unwrap_or(0));
    if !s.is_empty() {
        parts.push(s);
    }
    for k in ["family", "params", "quant"] {
        let v = m[k].as_str().unwrap_or("").trim();
        if !v.is_empty() {
            parts.push(v.to_string());
        }
    }
    if m["embedding"].as_bool().unwrap_or(false) {
        parts.push("for embeddings: it can't answer".into());
    } else {
        match m["tools"].as_bool() {
            Some(true) => parts.push("uses tools".into()),
            Some(false) => parts.push("no tools".into()),
            None => {}
        }
    }
    if m["vision"].as_bool().unwrap_or(false) {
        parts.push("sees images".into());
    }
    parts.join(" · ")
}

/// What a model offered for download says: its size, what it's good for,
/// whether it uses tools and how it fits this computer
pub fn offer_line(o: &Offer, ram: u64) -> String {
    let mut s = format!("{:.1} GB · {}", o.gb, o.good_for);
    if o.tools {
        s += " · uses tools";
    }
    if o.vision {
        s += " · sees images";
    }
    match ollama::fit(o, ram) {
        Fit::Good => {}
        Fit::Tight => s += " · may be slow on this computer",
        Fit::TooBig => s += &format!(" · needs about {:.0} GB of memory", o.ram_gb),
    }
    s
}

/// The settings the features' choices are read from, as config.json has them
pub fn choices(cx: &Ctx) -> Value {
    let mut v = json!({});
    for key in Feature::ALL.iter().map(|f| f.key()).chain([ollama::DEFAULT_KEY, "ai.model", "ai.cloudModel", "ai.ollamaUrl"]) {
        let (a, b) = key.split_once('.').unwrap_or((key, ""));
        v[a][b] = Value::from(cx.s(key));
    }
    v["ai"]["models"] = cx.get("ai.models");
    v["ai"]["modelOrder"] = cx.get("ai.modelOrder");
    v
}

/// The one model row: every model there is (the registry's list, local
/// first) and Automatic; it writes `ai.model`, which every surface reads
pub fn the_model_row(cx: &mut Ctx, names: &[String]) -> Row {
    let cfg = choices(cx);
    let list = registry::list(&cfg, names);
    let cur = registry::chosen_key(&cfg);
    let mut options = vec!["Automatic (a model on this computer first)".to_string()];
    options.extend(list.iter().map(|e| e.label()));
    let index = if cur.is_empty() { 0 } else { list.iter().position(|e| e.key == cur || registry::local_name(&cur).is_some_and(|n| e.local && ollama::same_tag(n, &e.ollama))).map_or(-1, |i| i as i32 + 1) };
    let values: Vec<Value> = std::iter::once(Value::from("")).chain(list.iter().map(|e| Value::from(e.key.clone()))).collect();
    let id = cx.pick_values("ai.model", values);
    let now = registry::chosen(&cfg, &list).map(|e| format!("Uses {} now", e.label())).unwrap_or_else(|| "No model yet: download one below, or add a cloud model".into());
    let mut r = Row::new("Model").icon("sparkle").detail(format!("{now}. The sidebar, Search, the assistant, voice and Circle to Search all use it; a cloud model is asked about before anything is sent")).choice(&options, index, id).width(260.0);
    if index < 0 {
        r = r.placeholder(format!("{} (not here)", registry::local_name(&cur).unwrap_or(&cur)));
    }
    r
}

/// The model a feature uses now, of the ones here (None: none here); as
/// each feature picks: its choice, else the default, else the assistant's
/// small default, Live Translate's families, the sidebar's model when it's Ollama's
pub fn effective(cfg: &Value, f: Feature, names: &[String]) -> Option<String> {
    let pref = ollama::preferred(cfg, f);
    let list = tessera_core::services::ai::models::read(&cfg["ai"]["models"]);
    let sidebar = list.iter().find(|m| m.key == cfg["ai"]["model"].as_str().unwrap_or("")).or(list.first()).filter(|m| m.provider == "ollama").map(|m| m.id.clone()).unwrap_or_default();
    match f {
        Feature::Assistant | Feature::Voice => ollama::pick(names, &ollama::assistant_wanted(&pref), &[]),
        Feature::Translate => ollama::pick(names, &[&pref, &sidebar], ollama::TRANSLATE_FAMILIES),
        Feature::TextActions | Feature::Digest => ollama::pick(names, &[&pref, &sidebar], &[]),
    }
}

/// The models here that can answer (the assistant's list)
pub fn names(cx: &Ctx) -> Vec<String> {
    setup(cx)["models"].as_array().map(|l| l.iter().filter_map(|m| m.as_str().map(String::from)).collect()).unwrap_or_default()
}

/// A choice row: `key`'s model of `names` ("" first: `first`), its line under it
fn model_choice(cx: &mut Ctx, label: &str, key: &'static str, first: String, names: &[String], detail: String) -> Row {
    let cur = cx.s(key);
    let mut options = vec![first];
    options.extend(names.iter().cloned());
    let index = if cur.is_empty() { 0 } else { names.iter().position(|n| ollama::same_tag(n, &cur)).map_or(-1, |i| i as i32 + 1) };
    let values: Vec<Value> = std::iter::once(Value::from("")).chain(names.iter().map(|n| Value::from(n.clone()))).collect();
    let id = cx.pick_values(key, values);
    let mut r = Row::new(label).detail(detail).choice(&options, index, id).width(240.0);
    if index < 0 {
        // (chosen, but not here any more: said, and the feature uses another)
        r = r.placeholder(format!("{cur} (not here)"));
    }
    r
}

/// The row that chooses a feature's model (here, and on the feature's own page)
pub fn feature_row(cx: &mut Ctx, f: Feature) -> Row {
    let names = names(cx);
    let cfg = choices(cx);
    let default = registry::local_name(&cx.s("ai.model")).map(String::from).unwrap_or_default();
    let first = match f.falls_back_to() {
        Some(up) => format!("Same as the {}", up.name().to_lowercase()),
        None if default.is_empty() => "Same as the model (automatic)".to_string(),
        None => format!("Same as the model ({default})"),
    };
    let now = match effective(&cfg, f, &names) {
        Some(m) => format!("Uses {m} now"),
        None => "No model on this computer yet: it asks before using your cloud model".to_string(),
    };
    model_choice(cx, f.name(), f.key(), first, &names, now)
}

pub fn page(cx: &mut Ctx, p: &mut Page) {
    p.title = "Models".into();
    let st = setup(cx);
    // (what Ollama has: asked as the page opens, and read in detail again
    // whenever the host's list changes: a download done, a model deleted,
    // Ollama started or stopped)
    if !cx.local_b("ai.models.asked") {
        cx.local_set("ai.models.asked", true);
        cx.ask(G, "refresh", json!([]));
    }
    let names_now = names(cx);
    let sig = format!("{}|{}", st["running"].as_bool().unwrap_or(false), names_now.join(","));
    if cx.local_s("ai.models.sig") != sig || !cx.local.contains_key("ai.models.inv") {
        if !cx.local_b("ai.models.inv.busy") {
            cx.local_set("ai.models.sig", sig);
            let base = ollama::base(&json!({"ai": {"ollamaUrl": cx.s("ai.ollamaUrl")}}));
            cx.spawn("ai.models.inv", move || ollama::inventory(&base));
        }
    }
    let inv = cx.local.get("ai.models.inv").cloned().unwrap_or(Value::Null);
    let has = st["hasOllama"].as_bool().unwrap_or(false);
    let running = st["running"].as_bool().unwrap_or(false) || inv["running"].as_bool().unwrap_or(false);
    let installing = st["installing"].as_bool().unwrap_or(false);
    let managing = st["managing"].as_str().unwrap_or("").to_string();
    let error = st["error"].as_str().unwrap_or("").to_string();
    let pulling = st["pulling"].as_str().unwrap_or("").to_string();
    let progress = st["progress"].as_f64().unwrap_or(0.0);
    let words = st["words"].as_str().unwrap_or("").to_string();
    let local = inv["local"].as_bool().unwrap_or(true);
    let ram = inv["ram"].as_u64().unwrap_or(0);
    let free = inv["free"].as_u64().unwrap_or(0);
    let can = (has || running) && local;

    // ── On this computer ──
    let (detail, button, what): (String, Option<&'static str>, &'static str) = if !local {
        (format!("Ollama at {} is on another computer. Add it under Cloud models to use it.", cx.s("ai.ollamaUrl")), None, "")
    } else if installing {
        ("Installing Ollama…".into(), Some("Installing…"), "")
    } else if !managing.is_empty() {
        (format!("{}…", capitalised(&managing)), Some("Wait"), "")
    } else if !has && !running {
        ("Not installed. It comes from your system's packages; installing asks for your password once.".into(), Some("Install"), "install")
    } else if !running {
        ("Installed, not running. It starts by itself when a feature needs it.".into(), Some("Start"), "serve")
    } else {
        let v = inv["version"].as_str().unwrap_or("");
        (if v.is_empty() { "Running".to_string() } else { format!("Running, version {v}") }, Some("Stop"), "stopServe")
    };
    let act = cx.on(move |cx, _| {
        if !what.is_empty() {
            cx.ask(G, what, json!([]));
        }
    });
    let g = p.group("On this computer");
    g.footer("Models here run with Ollama: nothing you ask them leaves this computer. Every AI feature uses one when it's here, and asks before anything goes to a cloud model.");
    let mut r = Row::new("Ollama").icon("cpu").detail(detail);
    if let Some(b) = button {
        let o = btn(b).off(what.is_empty());
        r = r.buttons(vec![if what == "install" { o.icon("download-simple").primary() } else { o }], act);
    }
    g.row(r);
    if !error.is_empty() {
        g.row(Row::new(error).tone(2));
    }
    let list: Vec<Value> = inv["models"].as_array().cloned().unwrap_or_default();
    if running && inv.is_null() {
        g.row(Row::text("Reading the models…"));
    } else if running && list.is_empty() {
        g.row(Row::text("No models yet. Download one below."));
    }
    for m in &list {
        let name = m["name"].as_str().unwrap_or("").to_string();
        if name.is_empty() {
            continue;
        }
        let chosen_local = registry::local_name(&cx.s("ai.model")).map(String::from).unwrap_or_default();
        let is_default = !chosen_local.is_empty() && ollama::same_tag(&name, &chosen_local);
        let chat = !m["embedding"].as_bool().unwrap_or(false);
        let mut opts = Vec::new();
        if chat && !is_default {
            opts.push(btn("Use this model"));
        }
        opts.push(btn("Delete").danger().off(!managing.is_empty()));
        let (n2, sz) = (name.clone(), size(m["bytes"].as_u64().unwrap_or(0)));
        let use_default = chat && !is_default;
        let id = cx.on(move |cx, a| {
            if use_default && a.i == 0 {
                cx.set("ai.model", registry::local_key(&n2));
            } else if cx.confirmed(&format!("ollamaDelete:{n2}"), format!("Press Delete again to delete {n2}{}", if sz.is_empty() { String::new() } else { format!(" and free {sz}") })) {
                cx.ask(G, "delete", json!([n2]));
            }
        });
        let line = details(m);
        g.row(Row::new(name).detail(if is_default { format!("In use · {line}") } else { line }).buttons(opts, id));
    }

    // ── The model every surface uses (the one registry), and the features
    // that may have their own ──
    let names = names_now;
    let mut rows = vec![the_model_row(cx, &names)];
    if !names.is_empty() {
        for f in Feature::ALL.into_iter().filter(|f| !f.follows_the_one_model()) {
            rows.push(feature_row(cx, f));
        }
    }
    let g = p.group("Which model to use");
    g.footer("One model for every surface. A model that can use tools suits the assistant and voice commands best; text actions, Live Translate and the digest may have their own.");
    for r in rows {
        g.row(r);
    }

    // ── Download a model ──
    let suggested = ollama::suggest(ram);
    let have = |n: &str| list.iter().any(|m| m["name"].as_str().is_some_and(|x| ollama::same_tag(x, n)));
    let mut rows = Vec::new();
    for o in ollama::CATALOG {
        let busy_here = pulling == o.name;
        let need = (o.gb as f64 * 1e9) as u64;
        let room = ollama::disk_ok(free, need);
        let mut detail = offer_line(o, ram);
        if !room && !have(o.name) {
            detail = format!("Not enough space: {} free · {detail}", size(free));
        }
        let name = o.name;
        let id = cx.on(move |cx, _| {
            if busy_here {
                cx.ask(G, "cancelPull", json!([]));
            } else {
                cx.ask(G, "pull", json!([name, "quiet"]));
            }
        });
        let label = if o.name == suggested.name { format!("{} (suggested)", o.label) } else { o.label.to_string() };
        let mut r = Row::new(label).icon(if o.tools { "sparkle" } else { "pencil-simple-line" });
        if have(o.name) {
            r = r.detail(format!("Downloaded · {}", o.good_for));
        } else if busy_here {
            r = r.detail(format!("{words} ({:.0}%)", progress * 100.0)).buttons(vec![btn("Cancel")], id);
        } else {
            let b = btn("Download").icon("download-simple").off(!pulling.is_empty() || !room || !can);
            r = r.detail(detail).buttons(vec![if o.name == suggested.name { b.primary() } else { b }], id);
        }
        rows.push(r);
    }
    // (a download of a model by name: its progress here too)
    if !pulling.is_empty() && !ollama::CATALOG.iter().any(|o| o.name == pulling) {
        let stop = cx.on(|cx, _| cx.ask(G, "cancelPull", json!([])));
        rows.push(Row::new(format!("Downloading {pulling}")).detail(format!("{words} ({:.0}%)", progress * 100.0)).buttons(vec![btn("Cancel")], stop));
    }
    let typed = cx.local_s("ai.models.name").trim().to_string();
    let go = cx.on(|cx, _| {
        let n = cx.local_s("ai.models.name").trim().to_string();
        if ollama::name_ok(&n) {
            cx.ask(G, "pull", json!([n, "quiet"]));
            cx.local_set("ai.models.name", "");
        }
    });
    let enter = super::super::accounts::action(|cx, _| {
        let n = cx.local_s("ai.models.name").trim().to_string();
        if ollama::name_ok(&n) {
            cx.ask(G, "pull", json!([n, "quiet"]));
            cx.local_set("ai.models.name", "");
        }
    });
    rows.push(
        field(cx, "ai.models.name", "Download by name", "mistral:7b", 240.0, false, Some(enter)).detail(if !typed.is_empty() && !ollama::name_ok(&typed) {
            "That isn't a model name: letters, numbers, dots, dashes, colons and slashes".to_string()
        } else {
            "Any model in Ollama's library, by its name and tag".to_string()
        }),
    );
    rows.push(Row::new(format!("Download {typed}")).visible(!typed.is_empty() && ollama::name_ok(&typed)).buttons(vec![btn("Download").icon("download-simple").off(!pulling.is_empty() || !can)], go));
    let open = cx.on(|cx, _| cx.ask("about", "openLink", json!(["https://ollama.com/library"])));
    rows.push(Row::new("More models").detail("ollama.com/library lists every model Ollama can download").buttons(vec![btn("Open")], open));
    let g = p.group("Download a model");
    g.footer(memory_words(ram, free, suggested));
    for r in rows {
        g.row(r);
    }

    // ── Cloud models: the person's own (the sidebar's), and the form ──
    p.part(cx, "Cloud models", super::super::accounts::ai::models_cloud);
}

/// "Starting" from "starting"
fn capitalised(s: &str) -> String {
    let mut c = s.chars();
    c.next().map(|f| f.to_uppercase().collect::<String>() + c.as_str()).unwrap_or_default()
}

/// The download group's footer: the memory, the room, what suits it
pub fn memory_words(ram: u64, free: u64, suggested: &Offer) -> String {
    let mut s = String::new();
    if ram > 0 {
        s += &format!("This computer has {:.0} GB of memory", ram as f64 / 1e9);
        if free > 0 {
            s += &format!(" and {} free for models", size(free));
        }
        s += &format!(": {} suits it best. ", suggested.label);
    }
    s + "Bigger models answer better and more slowly. Downloads go on while Settings is closed."
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_models_line() {
        let m = json!({"name": "qwen2.5:3b", "bytes": 1929912432u64, "family": "qwen2", "params": "3.1B", "quant": "Q4_K_M", "tools": true});
        assert_eq!(details(&m), "1.9 GB · qwen2 · 3.1B · Q4_K_M · uses tools");
        assert_eq!(details(&json!({"bytes": 274302450u64, "family": "nomic-bert", "embedding": true, "tools": false})), "274 MB · nomic-bert · for embeddings: it can't answer");
        // (tools not said: nothing said)
        assert_eq!(details(&json!({"family": "gemma3", "tools": null, "vision": true})), "gemma3 · sees images");
        assert_eq!(size(0), "");
    }

    #[test]
    fn offers_say_how_they_fit() {
        let q7 = ollama::CATALOG.iter().find(|o| o.name == "qwen2.5:7b").unwrap();
        assert!(offer_line(q7, 32_000_000_000).ends_with("uses tools"));
        assert!(offer_line(q7, 12_000_000_000).ends_with("may be slow on this computer"));
        assert!(offer_line(q7, 8_000_000_000).ends_with("needs about 16 GB of memory"));
        assert!(memory_words(16_300_000_000, 52_000_000_000, ollama::suggest(16_300_000_000)).starts_with("This computer has 16 GB of memory and 52.0 GB free for models: Gemma 4 E4B suits it best."));
        assert!(memory_words(0, 0, ollama::suggest(0)).starts_with("Bigger models"));
    }

    #[test]
    fn what_each_feature_uses_now() {
        let names: Vec<String> = ["llama3.2:latest", "qwen2.5:3b", "aya:8b"].iter().map(|s| s.to_string()).collect();
        let cfg = json!({"ai": {"localModel": "", "model": ""}, "assistant": {"model": ""}});
        // (nothing chosen: the assistant's small default, translate's families, else the first)
        assert_eq!(effective(&cfg, Feature::Assistant, &names).as_deref(), Some("qwen2.5:3b"));
        assert_eq!(effective(&cfg, Feature::Voice, &names).as_deref(), Some("qwen2.5:3b"));
        assert_eq!(effective(&cfg, Feature::Translate, &names).as_deref(), Some("aya:8b"));
        assert_eq!(effective(&cfg, Feature::Digest, &names).as_deref(), Some("llama3.2:latest"));
        // (a default for all of them, and one feature its own)
        let cfg = json!({"ai": {"localModel": "llama3.2"}, "textActions": {"localModel": "aya:8b"}});
        assert_eq!(effective(&cfg, Feature::Assistant, &names).as_deref(), Some("llama3.2:latest"));
        assert_eq!(effective(&cfg, Feature::TextActions, &names).as_deref(), Some("aya:8b"));
        assert_eq!(effective(&cfg, Feature::Translate, &names).as_deref(), Some("llama3.2:latest"));
        // (none here)
        assert_eq!(effective(&cfg, Feature::Digest, &[]), None);
        // (the sidebar's model, when it's Ollama's and nothing's chosen)
        let cfg = json!({"ai": {"models": [{"provider": "ollama", "id": "aya:8b"}]}});
        assert_eq!(effective(&cfg, Feature::Digest, &names).as_deref(), Some("aya:8b"));
    }
}
