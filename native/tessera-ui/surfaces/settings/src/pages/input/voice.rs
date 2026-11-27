//! Voice commands (a part of Keyboard, after Dictation): the shortcut, the
//! wake word, and whether what the rules don't know goes to the assistant
//! (the assistant's, and voice's own model and asking before the cloud, are
//! AI & Sidebar's). A part of Keyboard and of AI & Sidebar → Assistant.
//! The shell's Voice service (host/desktop voice.rs) reads these.

use super::super::super::model::{Ctx, Page, Row};

pub fn voice(cx: &mut Ctx, p: &mut Page) {
    let wake = cx.b("voice.wakeWord");
    let wt = cx.toggle("voice.wakeWord");
    let ai = cx.b("voice.ai");
    let at = cx.toggle("voice.ai");
    let ask = !cx.b("voice.cloudNoAsk");
    let at2 = cx.toggle("voice.cloudNoAsk");
    let open = cx.link("ai/assistant", "");
    // (on the Assistant page itself: no link to it)
    let here = cx.page == "ai/assistant";
    let model = super::super::ai::models::feature_row(cx, tessera_core::services::ai::ollama::Feature::Voice).visible(ai);
    p.group("")
        .footer("Hold Super+J, say what to do, then let go: “open Firefox”, “go to space 3”, “set a timer for 10 minutes”, “turn off Wi-Fi”, “volume 40”, “search the web for…”, “lock the screen”, “take a screenshot”. What you say is turned into text on this computer, with Dictation's speech model. Closing apps, quitting and changing settings wait for you to click Yes or say “yes”; the rest can be undone for a moment.")
        .row(Row::new("Wake word “Hey Tessera”")
            .detail("Listen for “Hey Tessera” instead of pressing the key. It listens all the time while it's on, all on this computer: nothing is kept or sent, and the microphone indicator shows. Uses the Tiny speech model when it's downloaded.")
            .switch(wake, wt))
        .row(Row::new("Ask the assistant the rest")
            .detail("Anything the built-in commands don't know goes to the assistant in the island, which answers and can use the same commands. A model on this computer is used first; the model and the cloud question are in AI & Sidebar.")
            .switch(ai, at))
        .row(Row::new("Assistant settings").icon("chat-circle-dots").button("Open", open).visible(ai && !here))
        .row(Row::new("Ask before sending a voice request to a cloud model").detail("“Send to <model>?” each time, with no model on this computer").switch(ask, at2).visible(ai))
        .row(model);
}
