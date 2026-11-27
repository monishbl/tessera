//! Voice commands (a part of Keyboard, after Dictation): the shortcut, the
//! wake word, the AI for what the rules don't know, and asking before the
//! cloud. The shell's Voice service (host/desktop voice.rs) reads these.

use super::super::super::model::{Ctx, Page, Row};

pub fn voice(cx: &mut Ctx, p: &mut Page) {
    let wake = cx.b("voice.wakeWord");
    let wt = cx.toggle("voice.wakeWord");
    let ai = cx.b("voice.ai");
    let at = cx.toggle("voice.ai");
    let no_ask = cx.b("voice.dontAskCloud");
    let nt = cx.toggle("voice.dontAskCloud");
    let local = cx.s("voice.localModel");
    let lt = cx.text("voice.localModel");
    p.group("")
        .footer("Hold Super+J, say what to do, then let go: “open Firefox”, “go to space 3”, “set a timer for 10 minutes”, “turn off Wi-Fi”, “volume 40”, “search the web for…”, “lock the screen”, “take a screenshot”. What you say is turned into text on this computer, with Dictation's speech model. Closing apps, quitting and changing settings wait for you to click Yes or say “yes”; the rest can be undone for a moment.")
        .row(Row::new("Wake word “Hey Tessera”")
            .detail("Listen for “Hey Tessera” instead of pressing the key. It listens all the time while it's on, all on this computer: nothing is kept or sent, and the microphone indicator shows. Uses the Tiny speech model when it's downloaded.")
            .switch(wake, wt))
        .row(Row::new("Use AI for other requests")
            .detail("Anything the built-in commands don't know goes to an AI, which can only pick one of the same commands. A model on this computer (Ollama) is used first, else your AI model in Settings → AI.")
            .switch(ai, at))
        .row(Row::new("Don't ask before sending to the cloud")
            .detail("Off: you're asked each time before your words go to a model that isn't on this computer. Only the words you said are sent.")
            .visible(ai)
            .switch(no_ask, nt))
        .row(Row::new("Local model")
            .detail("The Ollama model to use. Empty: the first one pulled.")
            .visible(ai)
            .field(local, "llama3.2", lt)
            .width(220.0));
}
