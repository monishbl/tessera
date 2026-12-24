//! Which controls this computer can use, as last known (24 Dec). Until the
//! shell's first sure answer after a start every control counted as usable,
//! so Control Center's first opening drew them all, then took some away and
//! moved the rest half a second in. Now the last known answer is kept across
//! starts (~/.local/state/tessera/control-center.json: control names and
//! yes or no, nothing else), and holds until the shell is sure.

use crate::bridge::Said;
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::path::PathBuf;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Known {
    usable: BTreeMap<String, bool>,
}

fn file() -> PathBuf {
    tessera_core::util::state_dir().join("control-center.json")
}

impl Known {
    pub fn load() -> Self {
        std::fs::read(file()).ok().and_then(|b| serde_json::from_slice(&b).ok()).map(|v: Value| Self::from(&v)).unwrap_or_default()
    }

    /// (a file that isn't as written: nothing known)
    pub fn from(v: &Value) -> Self {
        let usable = v["usable"].as_object().map(|o| o.iter().filter_map(|(k, u)| Some((k.clone(), u.as_bool()?))).collect()).unwrap_or_default();
        Self { usable }
    }

    pub fn json(&self) -> Value {
        json!({"usable": self.usable})
    }

    /// The answer to go by for a control before the shell is sure: the last
    /// known one; None once it's sure, or when nothing is known
    pub fn until_sure(&self, said: &Said, id: &str) -> Option<bool> {
        if said.sure {
            return None;
        }
        self.usable.get(id).copied()
    }

    /// Note what's usable now; true when that's news
    pub fn note(&mut self, now: impl Iterator<Item = (String, bool)>) -> bool {
        let mut news = false;
        for (id, u) in now {
            news |= self.usable.insert(id, u) != Some(u);
        }
        news
    }

    /// Written on a thread (it waits for the disk)
    pub fn save(&self) {
        let text = self.json().to_string();
        tessera_core::work::spawn(move || {
            if let Err(e) = tessera_core::util::write_atomic(&file(), text.as_bytes()) {
                eprintln!("tessera-ui: control-center.json: {e}");
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::defs;

    fn shown(known: &Known, said: &Said) -> Vec<defs::Placed> {
        let saved: Vec<String> = defs::DEFAULT_LAYOUT.iter().map(|s| s.to_string()).collect();
        let usable = |id: &str| known.until_sure(said, id).unwrap_or_else(|| said.usable(id));
        defs::pack(&defs::layout(&saved, &usable), 4)
    }

    #[test]
    fn the_first_opening_after_a_start_has_its_tiles_in_their_final_places() {
        // (the report: Wi-Fi and Screen mirroring drawn, then gone, the rest gliding)
        let sure = Said::from(&json!({"sure": true, "modules": {"wifi": {"usable": false}, "mirroring": {"usable": false}}}));
        let mut known = Known::default();
        assert!(known.note(defs::DEFS.iter().map(|d| (d.id.to_string(), sure.usable(d.id)))));
        // the next start: read back, before any answer, and with an early one
        // that still thinks everything works
        let known = Known::from(&known.json());
        assert_eq!(shown(&known, &Said::default()), shown(&known, &sure));
        let early = Said::from(&json!({"sure": false, "modules": {"wifi": {"usable": true}}}));
        assert_eq!(shown(&known, &early), shown(&known, &sure));
        assert!(shown(&known, &Said::default()).iter().all(|p| p.id != "wifi" && p.id != "mirroring"));
    }

    #[test]
    fn a_sure_answer_wins_over_what_was_known() {
        let known = Known::from(&json!({"usable": {"wifi": false}}));
        let sure = Said::from(&json!({"sure": true, "modules": {"wifi": {"usable": true}}}));
        assert_eq!(known.until_sure(&sure, "wifi"), None);
        // (a shell that doesn't say whether it's sure, the QML one: it is)
        assert!(Said::from(&json!({"modules": {}})).sure);
        assert_eq!(known.until_sure(&Said::default(), "bluetooth"), None);
    }

    #[test]
    fn the_same_again_is_no_news() {
        let mut k = Known::default();
        assert!(k.note([("wifi".to_string(), true)].into_iter()));
        assert!(!k.note([("wifi".to_string(), true)].into_iter()));
        assert!(k.note([("wifi".to_string(), false)].into_iter()));
        assert_eq!(Known::from(&json!("broken")), Known::default());
    }
}
