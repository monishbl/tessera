//! The card's scene as plain logic: what the shell's state `tour` asks of
//! the card (its page, its words, the end) and the blur's glass shape (the
//! whole screen while the card is up, shrinking into the card at the end).

use serde_json::Value;
use tessera_core::theme::GlassShape;

/// The blur's own amount (the plugin's sigma, logical px)
pub const BLUR: f32 = 26.0;

/// What the shell's state says of the tour's card
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Scene {
    /// the tour's card is up (its blur with it)
    pub card: bool,
    /// the island guides a task (the card went into it)
    pub guiding: bool,
    /// intro | tip | resume | ending ("" none)
    pub stage: String,
    pub task: String,
    pub title: String,
    pub text: String,
    pub keys: Vec<String>,
    /// a tip's rows: what to try, what you get
    pub tips: Vec<(String, String)>,
    pub extra: bool,
    pub more: bool,
    pub at: i32,
    pub total: i32,
    /// the end: its line
    pub end: Option<String>,
    pub output: String,
    pub still: bool,
}

impl Scene {
    pub fn from_state(t: &Value) -> Scene {
        let n = |k: &str| t[k].as_i64().unwrap_or(0) as i32;
        let progress = n("progress");
        Scene {
            card: t["card"].as_bool().unwrap_or(false),
            guiding: t["on"].as_bool().unwrap_or(false),
            stage: t["stage"].as_str().unwrap_or("").to_string(),
            task: t["task"].as_str().unwrap_or("").to_string(),
            title: t["cardTitle"].as_str().unwrap_or("").to_string(),
            text: t["cardText"].as_str().unwrap_or("").to_string(),
            keys: t["preview"].as_array().map(|a| a.iter().filter_map(Value::as_str).map(String::from).collect()).unwrap_or_default(),
            tips: t["tips"].as_array().map(|a| a.iter().map(|r| (r["try"].as_str().unwrap_or("").to_string(), r["get"].as_str().unwrap_or("").to_string())).collect()).unwrap_or_default(),
            extra: t["extra"].as_bool().unwrap_or(false),
            more: t["more"].as_bool().unwrap_or(false),
            // (the card introduces the task after the ones done)
            at: (progress + 1).clamp(1, n("total").max(1)),
            total: n("total").max(1),
            end: t["end"]["line"].as_str().map(String::from),
            output: t["output"].as_str().unwrap_or("").to_string(),
            still: t["still"].as_bool().unwrap_or(false),
        }
    }

    /// The clip a task's card plays (What Tessera offers' clips)
    pub fn clip(&self) -> Option<&'static str> {
        if self.stage != "intro" {
            return None;
        }
        Some(match self.task.as_str() {
            "apps" => "search",
            "spaces" => "windows",
            "desk" => "control",
            "circle" => "circle",
            "sidebar" => "sidebar",
            _ => return None,
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

/// The blur's shape: no lens, rim or gloss, only the blur and its tint
/// (dark or light), and while it's the end card a soft shadow
pub fn shapes(b: Rect, radius: f32, opacity: f32, dark: bool, card: bool) -> Vec<GlassShape> {
    if opacity <= 0.002 || b.w < 1.0 || b.h < 1.0 {
        return Vec::new();
    }
    let tint = if dark { [0.05, 0.05, 0.07, 0.46] } else { [0.96, 0.96, 0.97, 0.5] };
    vec![[
        b.x, b.y, b.w, b.h, radius,
        0.0, 0.0, 0.0, 0.0,
        BLUR,
        0.0, 0.0,
        tint[0], tint[1], tint[2], tint[3],
        1.05,
        opacity,
        0.0,
        if card { 0.55 } else { 0.0 },
        if card { 36.0 } else { 0.0 },
    ]]
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn the_card_from_the_state() {
        let s = Scene::from_state(&json!({"card": true, "stage": "intro", "task": "desk", "cardTitle": "Control Center and notifications", "cardText": "…", "preview": ["Super", "Alt", "C"], "progress": 3, "total": 4}));
        assert!(s.card && !s.guiding);
        assert_eq!((s.at, s.total), (4, 4));
        assert_eq!(s.keys, vec!["Super", "Alt", "C"]);
        assert_eq!(s.clip(), Some("control"));
        let s = Scene::from_state(&json!({"card": false, "on": true, "stage": "task", "task": "apps"}));
        assert!(s.guiding && !s.card);
        assert_eq!(s.clip(), None, "the task's card only");
        let s = Scene::from_state(&json!({"card": true, "stage": "ending", "end": {"kind": "stopped", "line": "We'll continue next time."}}));
        assert_eq!(s.end.as_deref(), Some("We'll continue next time."));
        assert_eq!(Scene::from_state(&json!(null)), Scene { at: 1, total: 1, ..Scene::default() });
        let s = Scene::from_state(&json!({"card": true, "stage": "tip", "task": "apps", "tips": [{"try": "12*7+5", "get": "89"}]}));
        assert_eq!(s.tips, vec![("12*7+5".to_string(), "89".to_string())]);
        assert_eq!(s.clip(), None, "a tip has no clip");
        assert_eq!(Scene::from_state(&json!({"stage": "intro", "task": "spaces"})).clip(), Some("windows"));
    }

    #[test]
    fn the_blur_whole_or_the_end_card() {
        let full = shapes(Rect { x: 0.0, y: 0.0, w: 1920.0, h: 1080.0 }, 0.0, 1.0, true, false);
        assert_eq!(full.len(), 1);
        assert_eq!((full[0][9], full[0][11], full[0][19]), (BLUR, 0.0, 0.0), "blur, no rim, no shadow");
        let card = shapes(Rect { x: 440.0, y: 190.0, w: 1040.0, h: 700.0 }, 26.0, 1.0, false, true);
        assert_eq!((card[0][4], card[0][19] > 0.0), (26.0, true));
        assert!(shapes(Rect { x: 0.0, y: 0.0, w: 1920.0, h: 1080.0 }, 0.0, 0.0, true, false).is_empty());
    }
}
