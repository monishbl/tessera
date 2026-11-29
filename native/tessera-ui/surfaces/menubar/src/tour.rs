//! The tour's guide in the island (ui/tour.slint): the shell's state `tour`
//! (host shell tour.rs, tessera_core::tour::Tour::view_with) as TourView,
//! and where it shows: on the tour's screen only, open while a task runs on
//! the real desktop (over the other activities, as the assistant's card
//! takes the open island). There's no blur while it guides: the card that
//! introduces each task is the welcome surface's, and it's gone by then.
//! While Control Center or Notification Center is open the guide steps out
//! of the island to the right, beside them (`besideNow`), and is back in the
//! island the moment they close. The key caps light as they're held
//! (`held`) and pop when the shortcut arrives (`comboN`).

use crate::ui;
use serde_json::Value;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Here {
    /// the guide is open in this screen's island
    pub guide: bool,
}

pub fn here(t: &Value, output: &str) -> Here {
    let on_screen = t["output"].as_str().map_or(true, |o| o.is_empty() || o == output);
    Here { guide: on_screen && t["on"].as_bool() == Some(true) }
}

pub fn view(t: &Value, still: bool) -> ui::TourView {
    let s = |k: &str| t[k].as_str().unwrap_or("").to_string();
    let n = |k: &str| t[k].as_i64().unwrap_or(0) as i32;
    let keys: Vec<slint::SharedString> = t["keys"].as_array().map(|a| a.iter().filter_map(Value::as_str).map(Into::into).collect()).unwrap_or_default();
    // the step shown: the one being done (the celebration counts it done)
    let progress = n("progress");
    let at = if s("stage") == "task" { progress + 1 } else { progress };
    ui::TourView {
        on: t["on"].as_bool() == Some(true),
        stage: s("stage").into(),
        title: s("title").into(),
        line: s("line").into(),
        keys: tessera_core::rows::shared(keys),
        hint: s("hint").into(),
        action_label: t["action"]["label"].as_str().unwrap_or("").into(),
        action_act: t["action"]["act"].as_str().unwrap_or("").into(),
        progress,
        total: n("total").max(1),
        at: at.clamp(1, n("total").max(1)),
        extra: t["extra"].as_bool() == Some(true),
        beside: t["besideNow"].as_bool() == Some(true),
        held: tessera_core::rows::shared(t["held"].as_array().map(|a| a.iter().map(|b| b.as_bool() == Some(true)).collect::<Vec<bool>>()).unwrap_or_default()),
        combo_n: n("comboN"),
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
    fn the_guide_on_the_tours_screen_only() {
        let t = json!({"on": true, "output": "DP-1"});
        assert_eq!(here(&t, "DP-1"), Here { guide: true });
        assert_eq!(here(&t, "HDMI-A-1"), Here::default());
        // (the card up: no guide in the island)
        assert_eq!(here(&json!({"on": false, "card": true, "output": ""}), "DP-1"), Here::default());
        assert_eq!(here(&json!(null), "DP-1"), Here::default());
    }
}
