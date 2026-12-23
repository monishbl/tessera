//! AI & Sidebar → Writing & translation (Rust only, 28 Nov): text actions
//! on a selection (Super+Alt+G: their language, their model, asking before
//! the cloud; surfaces/textactions) and Live Translate (Circle to Search's
//! Translate and translated captions: accounts/ai.rs's live_translate).

use super::super::super::model::{Ctx, Page, Row};
use super::models::feature_row;
use serde_json::Value;
use tessera_core::services::ai::ollama::Feature;

pub fn page(cx: &mut Ctx, p: &mut Page) {
    p.title = "Writing & translation".into();
    let langs = super::super::accounts::ai::translate_targets(&tessera_core::locale::system_language());
    let cur = cx.s("textActions.translateTo");
    let labels: Vec<String> = langs.iter().map(|l| l.1.clone()).collect();
    let index = langs.iter().position(|l| l.0 == cur).map_or(-1, |i| i as i32);
    let lid = cx.pick_values("textActions.translateTo", langs.iter().map(|l| Value::from(l.0.clone())).collect());
    let mut lang = Row::new("Translate selections to").detail("Text actions' Translate").choice(&labels, index, lid).width(240.0);
    if index < 0 {
        lang = lang.placeholder(cur);
    }
    let ask = !cx.b("textActions.dontAskCloud");
    let at = cx.toggle("textActions.dontAskCloud");
    let model = feature_row(cx, Feature::TextActions);
    p.group("Text actions")
        .footer(format!("Select text anywhere and press {k}: fix the grammar, rewrite it, summarise, translate or define it. A model on this computer is used first. Text from an app marked private never leaves this computer.", k = super::super::input::keymap::said(cx, "text-actions", "SUPER ALT G")))
        .row(lang)
        .row(Row::new("Ask before sending to a cloud model").detail("“Send to <model>?” each time, with no model on this computer").switch(ask, at))
        .row(model);

    super::super::accounts::ai::live_translate(cx, p);
    let model = feature_row(cx, Feature::Translate);
    p.group("").row(model).row(Row::link("Private apps", "ai/privacy").icon("shield-check").detail("Apps whose text is never sent, for every AI feature"));
}
