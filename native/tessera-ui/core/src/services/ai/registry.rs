//! The one model registry (28 Nov, "one model system"): every model Tessera
//! can answer with, in one list, and the one setting that chooses among them.
//!
//!   - The list (`list`): the models Ollama has pulled on this computer first
//!     (asked live from localhost:11434: `ollama::pulled`), the small default
//!     (qwen2.5:3b) first of them when it's there; then the person's own
//!     models that run here (an Ollama or OpenAI-compatible record on
//!     localhost); then their cloud models. `ai.modelOrder` (optional, a list
//!     of keys) puts the ones it names first, in its order.
//!   - The choice: `ai.model`, the one setting every surface reads (the
//!     sidebar, Search, the island and centre assistant, voice, Circle to
//!     Search, text actions). A pulled model is `local:<name>`
//!     ("local:qwen2.5:3b"); a cloud one is its record's key, as before. ""
//!     is automatic: the first of the list, so a local model when there is one.
//!   - The cloud fallback (`cloud`): when nothing runs here, the model a
//!     request may go to after "Send to <model>?" (cloud_ask.rs): `ai.model`
//!     when it's a cloud one, else `ai.cloudModel` (the last cloud model
//!     chosen), else the first.
//!   - The move from the old keys (`migrate`, once): the assistant's own
//!     model (`assistant.model`) or the default local model (`ai.localModel`)
//!     becomes `ai.model`; the cloud model `ai.model` held is kept as
//!     `ai.cloudModel`, so local comes first everywhere and the cloud one stays
//!     a pick away.
//!
//! Settings → AI & Sidebar → Models and the sidebar's model menu show `list`
//! and write `ai.model`. Pure: the pulled names are passed in.

use super::models::{self, Model};
use super::ollama;
use serde_json::{json, Value};

/// A pulled model's key: `local:<its Ollama name>`
pub const LOCAL_PREFIX: &str = "local:";

pub fn local_key(name: &str) -> String {
    format!("{LOCAL_PREFIX}{name}")
}

/// The Ollama name in a `local:` key
pub fn local_name(key: &str) -> Option<&str> {
    key.strip_prefix(LOCAL_PREFIX).map(str::trim).filter(|n| !n.is_empty())
}

/// One model of the list
#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    /// what `ai.model` holds for it
    pub key: String,
    /// as shown ("Qwen2.5 3b", "Claude Sonnet")
    pub name: String,
    /// it runs on this computer: nothing leaves it, nothing is asked
    pub local: bool,
    /// the Ollama name when it's one Ollama runs here (the assistant's tool loop takes those)
    pub ollama: String,
    /// its record (a pulled model's made up: provider ollama, no key)
    pub model: Model,
}

impl Entry {
    /// "Qwen2.5 3b · On this computer", "Claude · Anthropic"
    pub fn label(&self) -> String {
        if self.local {
            format!("{} · On this computer", self.name)
        } else {
            format!("{} · {}", self.name, models::provider_name(&self.model.provider))
        }
    }
}

/// A pulled model as an entry
pub fn pulled_entry(name: &str) -> Entry {
    let mut m = ollama::as_model(name);
    m.key = local_key(name);
    Entry { key: m.key.clone(), name: m.name.clone(), local: true, ollama: name.to_string(), model: m }
}

/// The user's own records, as entries (a record that runs here is local)
fn record_entry(m: &Model, ollama_url: &str) -> Entry {
    let local = ollama::runs_here(m, ollama_url);
    Entry { key: m.key.clone(), name: m.name.clone(), local, ollama: if local && m.provider == "ollama" { m.id.clone() } else { String::new() }, model: m.clone() }
}

/// `ai.modelOrder`: the keys it names, in order
pub fn order(cfg: &Value) -> Vec<String> {
    cfg["ai"]["modelOrder"].as_array().map(|l| l.iter().filter_map(|k| k.as_str().map(str::trim).filter(|k| !k.is_empty()).map(String::from)).collect()).unwrap_or_default()
}

/// The list: pulled models first (the default first), the person's local
/// records, then their cloud models (`ai.cloudModel` first of those); then
/// `ai.modelOrder`'s keys first, in its order
pub fn list(cfg: &Value, pulled: &[String]) -> Vec<Entry> {
    let url = ollama::base(cfg);
    let records = models::read(&cfg["ai"]["models"]);
    let mut names: Vec<&String> = pulled.iter().filter(|n| ollama::usable(n)).collect();
    names.sort_by_key(|n| (ollama::ASSISTANT_ORDER.iter().position(|d| ollama::same_tag(n, d)).unwrap_or(usize::MAX), n.to_string()));
    let mut out: Vec<Entry> = names.iter().map(|n| pulled_entry(n)).collect();
    let mut local_records = Vec::new();
    let mut cloud = Vec::new();
    for m in &records {
        let e = record_entry(m, &url);
        if e.local {
            // (an Ollama record of a model already listed as pulled: once is enough)
            if m.provider == "ollama" && m.endpoint.is_empty() && pulled.iter().any(|p| ollama::same_tag(p, &m.id)) {
                continue;
            }
            local_records.push(e);
        } else {
            cloud.push(e);
        }
    }
    let last_cloud = cfg["ai"]["cloudModel"].as_str().unwrap_or("");
    cloud.sort_by_key(|e| e.key != last_cloud);
    out.extend(local_records);
    out.extend(cloud);
    let ord = order(cfg);
    if !ord.is_empty() {
        out.sort_by_key(|e| ord.iter().position(|k| *k == e.key).unwrap_or(usize::MAX));
    }
    out
}

/// `ai.model` as written ("" automatic)
pub fn chosen_key(cfg: &Value) -> String {
    cfg["ai"]["model"].as_str().unwrap_or("").trim().to_string()
}

/// The model every surface uses: `ai.model` when it's in the list, else the
/// first (local first). A `local:` choice whose model isn't pulled now (Ollama
/// stopped) falls to the first too. None: no model at all
pub fn chosen(cfg: &Value, list: &[Entry]) -> Option<Entry> {
    let want = chosen_key(cfg);
    if let Some(e) = list.iter().find(|e| e.key == want || local_name(&want).is_some_and(|n| ollama::same_tag(n, &e.ollama) && e.key.starts_with(LOCAL_PREFIX))) {
        return Some(e.clone());
    }
    list.first().cloned()
}

/// The person chose a cloud model on purpose (`ai.model` is one of their
/// records that doesn't run here): the surfaces ask it, after asking you
pub fn wants_cloud(cfg: &Value) -> bool {
    let want = chosen_key(cfg);
    if want.is_empty() || want.starts_with(LOCAL_PREFIX) {
        return false;
    }
    let url = ollama::base(cfg);
    models::read(&cfg["ai"]["models"]).iter().any(|m| m.key == want && !ollama::runs_here(m, &url))
}

/// The local model asked for: `ai.model`'s when it's `local:` (or a record
/// of theirs that Ollama runs here), else the old default local model
/// (`ai.localModel`, before the move); "" automatic (the small default, else any)
pub fn local_pref(cfg: &Value) -> String {
    let want = chosen_key(cfg);
    if let Some(n) = local_name(&want) {
        return n.to_string();
    }
    let url = ollama::base(cfg);
    if let Some(m) = models::read(&cfg["ai"]["models"]).into_iter().find(|m| m.key == want && m.provider == "ollama" && ollama::runs_here(m, &url)) {
        return m.id;
    }
    ollama::setting(cfg, ollama::DEFAULT_KEY)
}

/// The cloud model a request may go to (after asking): `ai.model` when it's
/// a cloud one, else `ai.cloudModel`, else the first that doesn't run here,
/// else the first of theirs; `Model::none()` when they have none
pub fn cloud(cfg: &Value) -> Model {
    let list = models::read(&cfg["ai"]["models"]);
    let url = ollama::base(cfg);
    let want = chosen_key(cfg);
    let last = cfg["ai"]["cloudModel"].as_str().unwrap_or("");
    list.iter()
        .find(|m| m.key == want)
        .or_else(|| list.iter().find(|m| !last.is_empty() && m.key == last))
        .or_else(|| list.iter().find(|m| !ollama::runs_here(m, &url)))
        .or(list.first())
        .cloned()
        .unwrap_or_else(Model::none)
}

/// The chosen model as Search names it ("Ask Qwen2.5 3b"), without asking
/// Ollama (it's read as the field changes): whether there is one, its name.
/// `ollama_here`: Ollama is installed (util::on_path)
pub fn shown(cfg: &Value, ollama_here: bool) -> (bool, String) {
    let want = chosen_key(cfg);
    if let Some(n) = local_name(&want) {
        return (true, ollama::pretty(n));
    }
    let list = models::read(&cfg["ai"]["models"]);
    if let Some(m) = list.iter().find(|m| m.key == want) {
        return (true, m.name.clone());
    }
    if ollama_here {
        let p = local_pref(cfg);
        return (true, ollama::pretty(if p.is_empty() { ollama::DEFAULT_MODEL } else { &p }));
    }
    match list.first() {
        Some(m) => (true, m.name.clone()),
        None => (false, "Add a model".into()),
    }
}

/// What choosing `key` writes: `ai.model`, and `ai.cloudModel` too for a cloud one
pub fn choose(key: &str, cloud_model: bool) -> Vec<(&'static str, Value)> {
    let mut out = vec![("ai.model", json!(key))];
    if cloud_model && !key.is_empty() {
        out.push(("ai.cloudModel", json!(key)));
    }
    out
}

/// The move from the old keys, once (host/shell common.rs's upgrades):
/// what to write, in order
pub fn migrate(cfg: &Value) -> Vec<(&'static str, Value)> {
    let mut out = Vec::new();
    let old = chosen_key(cfg);
    if old.starts_with(LOCAL_PREFIX) {
        return out;
    }
    let url = ollama::base(cfg);
    let records = models::read(&cfg["ai"]["models"]);
    let old_cloud = records.iter().find(|m| m.key == old && !ollama::runs_here(m, &url));
    if let Some(m) = old_cloud {
        if cfg["ai"]["cloudModel"].as_str().unwrap_or("").is_empty() {
            out.push(("ai.cloudModel", json!(m.key)));
        }
    }
    let local = [ollama::setting(cfg, "assistant.model"), ollama::setting(cfg, ollama::DEFAULT_KEY)].into_iter().find(|s| !s.is_empty());
    // (their sidebar ran a local record already: it stays chosen)
    let old_local = records.iter().any(|m| m.key == old && ollama::runs_here(m, &url));
    if !old_local {
        out.push(("ai.model", json!(local.map(|n| local_key(&n)).unwrap_or_default())));
    }
    if !ollama::setting(cfg, "assistant.model").is_empty() {
        out.push(("assistant.model", json!("")));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn keys(l: &[Entry]) -> Vec<String> {
        l.iter().map(|e| e.key.clone()).collect()
    }

    /// (claude, gemini, the local server): their keys, and the settings with gemini chosen
    fn setup() -> (String, String, String, Value) {
        let recs = json!([
            {"provider": "anthropic", "id": "claude-sonnet", "name": "Claude"},
            {"provider": "aistudio", "id": "gemini-2.5", "name": "Gemini"},
            {"provider": "custom", "id": "x", "endpoint": "http://127.0.0.1:8080/v1", "auth": "none", "name": "Local server"},
        ]);
        let m = models::read(&recs);
        let (c, g, l) = (m[0].key.clone(), m[1].key.clone(), m[2].key.clone());
        let cfg = json!({"ai": {"models": recs, "model": g}});
        (c, g, l, cfg)
    }

    fn s(v: &[&str]) -> Vec<String> {
        v.iter().map(|x| x.to_string()).collect()
    }

    #[test]
    fn local_models_come_first_the_default_first_of_them() {
        let (c, g, l, cfg) = setup();
        let pulled = s(&["llama3.2:latest", "nomic-embed-text:latest", "qwen2.5:3b"]);
        let li = list(&cfg, &pulled);
        assert_eq!(keys(&li), s(&["local:qwen2.5:3b", "local:llama3.2:latest", &l, &c, &g]));
        assert!(li[0].local && li[1].local && li[2].local && !li[3].local);
        assert_eq!(li[0].ollama, "qwen2.5:3b");
        assert_eq!(li[0].label(), "Qwen2.5 3b · On this computer");
        assert_eq!(li[3].label(), "Claude · Anthropic");
        // (no Ollama: the person's models only, local first)
        assert_eq!(keys(&list(&cfg, &[])), s(&[&l, &c, &g]));
        // (the last cloud model chosen leads the cloud ones)
        let mut k = cfg.clone();
        k["ai"]["cloudModel"] = json!(g);
        assert_eq!(keys(&list(&k, &[])), s(&[&l, &g, &c]));
    }

    #[test]
    fn the_order_setting_puts_its_keys_first() {
        let (c, g, l, mut cfg) = setup();
        let pulled = s(&["qwen2.5:3b", "gemma2:2b"]);
        cfg["ai"]["modelOrder"] = json!([c, "local:gemma2:2b"]);
        assert_eq!(keys(&list(&cfg, &pulled)), s(&[&c, "local:gemma2:2b", "local:qwen2.5:3b", &l, &g]));
        // (keys it names that aren't there are skipped)
        cfg["ai"]["modelOrder"] = json!(["gone", " "]);
        assert_eq!(keys(&list(&cfg, &pulled))[0], "local:qwen2.5:3b");
    }

    #[test]
    fn one_setting_chooses_for_every_surface() {
        let (c, _g, _l, mut cfg) = setup();
        let pulled = s(&["qwen2.5:3b", "llama3.2:latest"]);
        // (automatic: the first, the local default)
        cfg["ai"]["model"] = json!("");
        assert_eq!(chosen(&cfg, &list(&cfg, &pulled)).unwrap().key, "local:qwen2.5:3b");
        assert_eq!(local_pref(&cfg), "");
        assert!(!wants_cloud(&cfg));
        // (a local one by name, ":latest" or not)
        cfg["ai"]["model"] = json!("local:llama3.2");
        assert_eq!(chosen(&cfg, &list(&cfg, &pulled)).unwrap().key, "local:llama3.2:latest");
        assert_eq!(local_pref(&cfg), "llama3.2");
        // (a cloud one, on purpose)
        cfg["ai"]["model"] = json!(c);
        assert_eq!(chosen(&cfg, &list(&cfg, &pulled)).unwrap().key, c);
        assert!(wants_cloud(&cfg));
        assert_eq!(cloud(&cfg).key, c);
        // (a local one that isn't pulled now: the first)
        cfg["ai"]["model"] = json!("local:mistral");
        assert_eq!(chosen(&cfg, &list(&cfg, &pulled)).unwrap().key, "local:qwen2.5:3b");
        assert!(chosen(&json!({}), &[]).is_none());
        assert_eq!(local_name("local:qwen2.5:3b"), Some("qwen2.5:3b"));
        assert_eq!(local_name("local:"), None);
        assert_eq!(local_name("claude"), None);
    }

    #[test]
    fn the_cloud_fallback() {
        let (c, g, _l, mut cfg) = setup();
        cfg["ai"]["model"] = json!("local:qwen2.5:3b");
        // (none kept: the first that leaves the computer, not the local server)
        assert_eq!(cloud(&cfg).key, c);
        cfg["ai"]["cloudModel"] = json!(g);
        assert_eq!(cloud(&cfg).key, g);
        assert!(!cloud(&json!({})).configured());
        assert_eq!(choose(&c, true), vec![("ai.model", json!(c)), ("ai.cloudModel", json!(c))]);
        assert_eq!(choose("local:qwen2.5:3b", false), vec![("ai.model", json!("local:qwen2.5:3b"))]);
    }

    #[test]
    fn search_names_the_chosen_model_without_asking_ollama() {
        let (c, _g, _l, mut cfg) = setup();
        cfg["ai"]["model"] = json!("local:qwen2.5:3b");
        assert_eq!(shown(&cfg, true), (true, "Qwen2.5 3b".into()));
        cfg["ai"]["model"] = json!(c);
        assert_eq!(shown(&cfg, false), (true, "Claude".into()));
        // (automatic, Ollama installed: the local default; not installed: theirs)
        cfg["ai"]["model"] = json!("");
        assert_eq!(shown(&cfg, true).1, ollama::pretty(ollama::DEFAULT_MODEL));
        assert_eq!(shown(&cfg, false).1, "Claude");
        assert_eq!(shown(&json!({}), false), (false, "Add a model".into()));
    }

    #[test]
    fn the_old_keys_move_once() {
        // (the sidebar had Gemini, the assistant qwen: qwen everywhere, Gemini kept)
        let (_c, g, l, cfg) = setup();
        let mut a = cfg.clone();
        a["assistant"] = json!({"model": "qwen2.5:3b"});
        assert_eq!(migrate(&a), vec![("ai.cloudModel", json!(g)), ("ai.model", json!("local:qwen2.5:3b")), ("assistant.model", json!(""))]);
        // (no local choice anywhere: automatic, so local first)
        assert_eq!(migrate(&cfg), vec![("ai.cloudModel", json!(g)), ("ai.model", json!(""))]);
        // (the old default local model)
        let mut d = cfg.clone();
        d["ai"]["localModel"] = json!("llama3.2:3b");
        assert_eq!(migrate(&d)[1], ("ai.model", json!("local:llama3.2:3b")));
        // (already moved: nothing)
        let mut e = cfg.clone();
        e["ai"]["model"] = json!("local:qwen2.5:3b");
        assert!(migrate(&e).is_empty());
        // (a sidebar on their own local server stays on it)
        let mut f = cfg.clone();
        f["ai"]["model"] = json!(l);
        assert!(migrate(&f).is_empty());
    }
}
