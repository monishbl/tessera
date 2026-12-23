//! AI & Sidebar → Circle to Search (Rust only, 28 Nov): its AI parts. The
//! "Search the web" chip (the circled picture to Google Lens, after asking
//! once: circle.lensAccepted), translating what's circled (Live Translate),
//! and asking about it (the sidebar's model). Its edge light is a look:
//! Appearance → Circle to Search, linked here.

use super::super::super::model::{btn, Ctx, Page, Row};

pub fn page(cx: &mut Ctx, p: &mut Page) {
    p.title = "Circle to Search".into();
    let web = cx.b("circle.webSearch");
    let wt = cx.toggle("circle.webSearch");
    let said_yes = cx.b("circle.lensAccepted");
    let forget = cx.on(|cx, _| cx.set("circle.lensAccepted", false));
    let ask = !cx.b("translate.noAskCircle");
    let at = cx.toggle("translate.noAskCircle");
    p.group("")
        .footer(format!("Press {k}, then circle anything on the screen: search for it, copy its text, translate it, or ask the AI about it. The picture stays on this computer unless you choose one of these.", k = super::super::input::keymap::said(cx, "circle-search", "SUPER SHIFT Space")))
        .row(Row::new("Search the web").detail("A chip that sends the circled picture to Google Lens, after asking once").switch(web, wt))
        .row(Row::new("Google Lens").visible(web && said_yes).detail("You said yes to sending circled pictures to Google. Ask again next time?").buttons(vec![btn("Ask again")], forget))
        .row(Row::new("Ask before sending from Circle to Search").detail("Each time you translate, with no model on this computer").switch(ask, at));
    p.group("")
        .row(Row::link("Translate to", "ai/writing").target("Translate to").icon("translate").detail("Live Translate's language, in Writing & translation"))
        .row(Row::link("Models", "ai/models").icon("cpu").detail("Asking about what you circle uses your AI model; reading the picture needs one that can see"))
        .row(Row::link("Edge light", "appearance").target("Edge light").icon("circle-dashed").detail("How the screen's edge lights up while you circle, in Appearance"));
}
