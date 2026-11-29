//! The open island's "⋯" sheet (28 Nov, "island layout can be made
//! better"): the open live activity shows only its essentials (music: the
//! title and artist, the playhead, the controls); everything else is behind
//! one "⋯" button, in a sheet over the island: the Apps mixer, the output,
//! open in app, Cast, pin, Recent, Ask, which activity this is, and the
//! system's figures (battery, CPU, temperature, memory).
//!
//! One sheet at a time, on one screen's island. It closes on Esc, a click
//! outside it, "⋯" again, and whenever its island stops showing a card it
//! belongs to (the island closed, an alert took it over, the activity went).
//! While it's open the island's window covers the screen (as the assistant's
//! does), so the press outside lands on it; and it has the keyboard, so Esc
//! reaches it.

/// Which activities have a "⋯": all of them but the two that take the open
/// island over with their own buttons (the assistant, dictation)
pub fn has_more(kind: &str) -> bool {
    !kind.is_empty() && kind != "assistant" && kind != "dictation"
}

/// The open island's status line (battery, CPU, temperature, memory) in its
/// main view: only when no activity's card shows there (the idle island, or
/// the pin's rest, which shows nothing else). Never on the music view, nor
/// on any other activity's: there it's in the "⋯" sheet.
pub fn stats_in_view(event_inside: bool, card: Option<&str>, any_live: bool, pinned_rest: bool) -> bool {
    !event_inside && ((card.is_none() && !any_live) || pinned_rest)
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Sheet {
    /// the screen (output name) whose island has it open; None: closed
    on: Option<String>,
    /// the activity it was opened for (another one focused: it follows,
    /// while that one has a "⋯")
    kind: String,
}

impl Sheet {
    pub fn is_open(&self) -> bool {
        self.on.is_some()
    }

    /// Open on this screen's island
    pub fn open_on(&self, output: &str) -> bool {
        self.on.as_deref() == Some(output)
    }

    pub fn kind(&self) -> &str {
        &self.kind
    }

    /// What the island sent ("toggle": the ⋯ button; "escape"; "outside": a
    /// press outside the sheet; "close": one of its buttons did its thing),
    /// for its activity `kind`. True when it opened or closed.
    pub fn event(&mut self, output: &str, what: &str, kind: &str) -> bool {
        let was = self.on.clone();
        match what {
            "toggle" => {
                if self.open_on(output) {
                    self.on = None;
                } else if has_more(kind) {
                    self.on = Some(output.to_string());
                    self.kind = kind.to_string();
                }
            }
            "escape" | "outside" | "close" => self.on = None,
            _ => {}
        }
        if self.on.is_none() {
            self.kind.clear();
        }
        was != self.on
    }

    /// The island as it is now on `output`: open (`expanded`, not showing an
    /// alert), with this card. The sheet closes when it's gone from under
    /// it. True when it closed.
    pub fn sync(&mut self, output: &str, expanded: bool, event_inside: bool, card: Option<&str>) -> bool {
        if !self.open_on(output) {
            return false;
        }
        let keep = expanded && !event_inside && card.is_some_and(has_more);
        if keep {
            // (another activity focused under it, a swipe: it follows)
            self.kind = card.unwrap_or_default().to_string();
            return false;
        }
        self.on = None;
        self.kind.clear();
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn toggle_opens_and_closes() {
        let mut s = Sheet::default();
        assert!(!s.is_open());
        assert!(s.event("DP-1", "toggle", "music"));
        assert!(s.open_on("DP-1"));
        assert!(!s.open_on("HDMI-A-1"));
        assert_eq!(s.kind(), "music");
        // ⋯ again
        assert!(s.event("DP-1", "toggle", "music"));
        assert!(!s.is_open());
        assert_eq!(s.kind(), "");
    }

    #[test]
    fn escape_and_outside_close_it() {
        let mut s = Sheet::default();
        s.event("DP-1", "toggle", "music");
        assert!(s.event("DP-1", "escape", "music"));
        assert!(!s.is_open());
        // (Esc with it closed: nothing to do)
        assert!(!s.event("DP-1", "escape", "music"));
        s.event("DP-1", "toggle", "timer");
        assert!(s.event("DP-1", "outside", "timer"));
        assert!(!s.is_open());
        s.event("DP-1", "toggle", "timer");
        assert!(s.event("DP-1", "close", "timer"));
        assert!(!s.is_open());
    }

    #[test]
    fn a_press_inside_it_keeps_it() {
        // (its buttons and rows send nothing to the sheet, or "close" when
        // they leave it; anything else it ignores)
        let mut s = Sheet::default();
        s.event("DP-1", "toggle", "music");
        assert!(!s.event("DP-1", "hover", "music"));
        assert!(!s.event("DP-1", "inside", "music"));
        assert!(s.open_on("DP-1"));
    }

    #[test]
    fn toggle_on_another_screen_moves_it() {
        let mut s = Sheet::default();
        s.event("DP-1", "toggle", "music");
        assert!(s.event("HDMI-A-1", "toggle", "music"));
        assert!(s.open_on("HDMI-A-1"));
        assert!(!s.open_on("DP-1"));
    }

    #[test]
    fn no_sheet_for_the_assistant_or_dictation() {
        let mut s = Sheet::default();
        assert!(!s.event("DP-1", "toggle", "assistant"));
        assert!(!s.event("DP-1", "toggle", "dictation"));
        assert!(!s.event("DP-1", "toggle", ""));
        assert!(!s.is_open());
        for k in ["music", "timer", "stopwatch", "call", "transfer", "recording", "captions", "screenShare", "sysupdate"] {
            assert!(has_more(k), "{k}");
        }
    }

    #[test]
    fn closes_with_the_island() {
        let mut s = Sheet::default();
        s.event("DP-1", "toggle", "music");
        // still open, the same card: stays
        assert!(!s.sync("DP-1", true, false, Some("music")));
        assert!(s.is_open());
        // another screen's island: not this one's business
        assert!(!s.sync("HDMI-A-1", false, false, None));
        assert!(s.is_open());
        // the island closed (the pointer left, unpinned)
        assert!(s.sync("DP-1", false, false, Some("music")));
        assert!(!s.is_open());
    }

    #[test]
    fn closes_when_an_alert_takes_the_island() {
        let mut s = Sheet::default();
        s.event("DP-1", "toggle", "music");
        assert!(s.sync("DP-1", true, true, Some("music")));
        assert!(!s.is_open());
    }

    #[test]
    fn follows_a_swipe_and_closes_when_the_activity_goes() {
        let mut s = Sheet::default();
        s.event("DP-1", "toggle", "music");
        assert!(!s.sync("DP-1", true, false, Some("timer")));
        assert_eq!(s.kind(), "timer");
        // swiped onto dictation (no ⋯ there)
        assert!(s.sync("DP-1", true, false, Some("dictation")));
        s.event("DP-1", "toggle", "music");
        // the music stopped: no card
        assert!(s.sync("DP-1", true, false, None));
        assert!(!s.is_open());
    }

    #[test]
    fn stats_never_on_the_music_view() {
        assert!(!stats_in_view(false, Some("music"), true, false));
        assert!(!stats_in_view(false, Some("timer"), true, false));
        assert!(!stats_in_view(false, Some("call"), true, false));
        // the idle island has them
        assert!(stats_in_view(false, None, false, false));
        // live activities as rows, no card (30 Nov): not there either
        assert!(!stats_in_view(false, None, true, false));
        // the pin's rest shows them alone (no card shows there)
        assert!(stats_in_view(false, Some("music"), true, true));
        // an alert open: never
        assert!(!stats_in_view(true, None, false, false));
    }
}
