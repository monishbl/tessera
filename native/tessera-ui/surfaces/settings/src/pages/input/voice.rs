//! Voice commands (a part of Keyboard, after Dictation): the shortcut, the
//! talk mode (AI & Sidebar → Voice has it too), and whether what the rules don't know goes to the assistant
//! (the assistant's, and voice's own model and asking before the cloud, are
//! AI & Sidebar's). A part of Keyboard and of AI & Sidebar → Assistant.
//! The shell's Voice service (host/desktop voice.rs) reads these.

use super::super::super::model::{Ctx, Page, Row};

pub fn voice(cx: &mut Ctx, p: &mut Page) {
    let (labels, mi, set_mode, what) = super::super::ai::voice::talk_mode(cx);
    let mode = Row::new("Talk mode").icon("microphone").detail(what).choice(&labels, mi, set_mode).width(200.0);
    let ai = cx.b("voice.ai");
    let at = cx.toggle("voice.ai");
    let ask = !cx.b("voice.cloudNoAsk");
    let at2 = cx.toggle("voice.cloudNoAsk");
    let open = cx.link("ai/assistant", "");
    // (on the Assistant page itself: no link to it)
    let here = cx.page == "ai/assistant";
    let model = super::super::ai::models::feature_row(cx, tessera_core::services::ai::ollama::Feature::Voice).visible(ai);
    p.group("")
        .footer(format!("Tap {k} and say what to do: “open Firefox”, “go to space 3”, “set a timer for 10 minutes”, “turn off Wi-Fi”, “volume 40”, “search the web for…”, “lock the screen”, “take a screenshot”. What you say is turned into text on this computer (the speech recognizer is in AI & Sidebar → Voice). Closing apps, quitting and changing settings wait for you to click Yes or say “yes”; the rest can be undone for a moment.", k = super::super::input::keymap::said(cx, "voice", "SUPER J")))
        .row(mode)
        .row(Row::new("Ask the assistant the rest")
            .detail("Anything the built-in commands don't know goes to the assistant in the island, which answers and can use the same commands. A model on this computer is used first; the model and the cloud question are in AI & Sidebar.")
            .switch(ai, at))
        .row(Row::new("Assistant settings").icon("chat-circle-dots").button("Open", open).visible(ai && !here))
        .row(Row::new("Ask before sending a voice request to a cloud model").detail("“Send to <model>?” each time, with no model on this computer").switch(ask, at2).visible(ai))
        .row(model);
}
