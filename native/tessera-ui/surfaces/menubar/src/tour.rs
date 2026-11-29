//! The tour's guide in the island (ui/tour.slint): the shell's state `tour`
//! (host shell tour.rs, tessera_core::tour::Tour::view) as TourView, and
//! where it shows: on the scene's screen only, open while the tour runs
//! (over the other activities, as dictation's and the assistant's cards
//! take the open island), and the bar's own items hidden while the scene's
//! blur is up (only the island comes above it).

use crate::ui;
use serde_json::Value;

/// What the state says, for one bar's screen
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Here {
    /// the guide is open in this screen's island
    pub guide: bool,
    /// the scene's blur is up on this screen: the bar's items hide, and the
    /// island too unless it's the guide
    pub scene: bool,
    /// the bar comes up on the overlay layer, above where the blur will be
    /// (before the blur: it waits for the bar)
    pub lift: bool,
}

pub fn here(t: &Value, output: &str) -> Here {
    let on_screen = t["output"].as_str().map_or(true, |o| o.is_empty() || o == output);
    let guide = on_screen && t["on"].as_bool() == Some(true);
    Here { guide, scene: on_screen && t["scene"].as_bool() == Some(true), lift: guide || (on_screen && t["lift"].as_bool() == Some(true)) }
}

pub fn view(t: &Value, still: bool) -> ui::TourView {
    let s = |k: &str| t[k].as_str().unwrap_or("").to_string();
    let n = |k: &str| t[k].as_i64().unwrap_or(0) as i32;
    let keys: Vec<slint::SharedString> = t["keys"].as_array().map(|a| a.iter().filter_map(Value::as_str).map(Into::into).collect()).unwrap_or_default();
    ui::TourView {
        on: t["on"].as_bool() == Some(true),
        stage: s("stage").into(),
        title: s("title").into(),
        line: s("line").into(),
        keys: tessera_core::rows::shared(keys),
        hint: s("hint").into(),
        action_label: t["action"]["label"].as_str().unwrap_or("").into(),
        action_act: t["action"]["act"].as_str().unwrap_or("").into(),
        progress: n("progress"),
        total: n("total").max(1),
        cheer_n: n("cheerN"),
        goal_n: n("goalN"),
        label: s("label").into(),
        still: still || t["still"].as_bool() == Some(true),
        check: tessera_core::icons::glyph("check").into(),
        sparkle: tessera_core::icons::glyph("sparkle").into(),
        badge: tessera_core::icons::glyph("circle-wavy").into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn the_guide_on_the_scenes_screen_only() {
        let t = json!({"on": true, "scene": true, "output": "DP-1"});
        assert_eq!(here(&t, "DP-1"), Here { guide: true, scene: true, lift: true });
        // (after a restart: the guide first, lifted; the blur only after)
        assert_eq!(here(&json!({"on": true, "scene": false, "lift": true, "output": "DP-1"}), "DP-1"), Here { guide: true, scene: false, lift: true });
        assert_eq!(here(&t, "HDMI-A-1"), Here::default());
        // the end card: the blur, no guide
        assert_eq!(here(&json!({"on": false, "scene": true, "output": ""}), "DP-1"), Here { guide: false, scene: true, lift: false });
        assert_eq!(here(&json!(null), "DP-1"), Here::default());
    }
}
