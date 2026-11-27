//! Voice commands (a part of Keyboard, after Dictation): the shortcut, the
//! wake word, and whether what the rules don't know goes to the assistant
//! (its model and its asking before the cloud are Settings → Assistant's).
//! The shell's Voice service (host/desktop voice.rs) reads these.

use super::super::super::model::{Ctx, Page, Row};

pub fn voice(cx: &mut Ctx, p: &mut Page) {
    let wake = cx.b("voice.wakeWord");
    let wt = cx.toggle("voice.wakeWord");
    let ai = cx.b("voice.ai");
    let at = cx.toggle("voice.ai");
    let open = cx.link("assistant", "");
    p.group("")
        .footer("Hold Super+J, say what to do, then let go: “open Firefox”, “go to space 3”, “set a timer for 10 minutes”, “turn off Wi-Fi”, “volume 40”, “search the web for…”, “lock the screen”, “take a screenshot”. What you say is turned into text on this computer, with Dictation's speech model. Closing apps, quitting and changing settings wait for you to click Yes or say “yes”; the rest can be undone for a moment.")
        .row(Row::new("Wake word “Hey Tessera”")
            .detail("Listen for “Hey Tessera” instead of pressing the key. It listens all the time while it's on, all on this computer: nothing is kept or sent, and the microphone indicator shows. Uses the Tiny speech model when it's downloaded.")
            .switch(wake, wt))
        .row(Row::new("Ask the assistant the rest")
            .detail("Anything the built-in commands don't know goes to the assistant in the island, which answers and can use the same commands. A model on this computer is used first; its model and the cloud question are in Settings → Assistant.")
            .switch(ai, at))
        .row(Row::new("Assistant settings").icon("chat-circle-dots").button("Open", open).visible(ai));
}
