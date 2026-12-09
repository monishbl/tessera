//! The lock screen's small widgets (Layout: Widgets): which show, in what
//! order (config.json's `lock.widgets`, Config.qml's default when it's
//! missing). Read by the lock (surfaces/lock) and changed by Settings →
//! Lock Screen, so both see the same list the same way.
//!
//! Only the ones the lock can already draw: battery, weather, the next event
//! and the open to-dos. Now Playing isn't one of them: it's its own card,
//! placed by `lock.notifications`.

use serde_json::Value;

/// Every widget, in today's order: (id, name in Settings)
pub const ALL: [(&str, &str); 4] = [("battery", "Battery"), ("weather", "Weather"), ("event", "Next event"), ("todos", "To-dos")];

/// The most the row under the clock holds (four 64 px plates fit any screen)
pub const MAX: usize = 4;

/// The setting's list as the lock reads it: missing or not a list is
/// today's four; `[]` is none (all turned off); unknown and repeated ids
/// are dropped, the order kept
pub fn parse(v: &Value) -> Vec<&'static str> {
    let Some(a) = v.as_array() else { return ALL.iter().map(|w| w.0).collect() };
    let mut out: Vec<&'static str> = Vec::new();
    for x in a {
        if let Some(id) = x.as_str().and_then(|s| ALL.iter().find(|w| w.0 == s)).map(|w| w.0) {
            if !out.contains(&id) {
                out.push(id);
            }
        }
    }
    out
}

/// The ones to draw now: the chosen ones in their order, those with
/// something to show (`has`: a battery, the weather in, an event, open
/// to-dos), at most `MAX`
pub fn shown(order: &[&'static str], has: impl Fn(&str) -> bool) -> Vec<&'static str> {
    order.iter().copied().filter(|id| has(id)).take(MAX).collect()
}

/// `id` turned on (to the end) or off
pub fn toggle(list: &[&'static str], id: &str) -> Vec<&'static str> {
    if list.contains(&id) {
        list.iter().copied().filter(|x| *x != id).collect()
    } else {
        let mut out = list.to_vec();
        out.extend(ALL.iter().map(|w| w.0).find(|x| *x == id));
        out
    }
}

/// `id` moved one place up (-1) or down (+1); as it was at either end
pub fn move_by(list: &[&'static str], id: &str, by: i32) -> Vec<&'static str> {
    let mut out = list.to_vec();
    if let Some(i) = out.iter().position(|x| *x == id) {
        let j = i as i64 + by.signum() as i64;
        if j >= 0 && (j as usize) < out.len() {
            out.swap(i, j as usize);
        }
    }
    out
}

/// For writing back to config.json
/// move_by among the widgets a look shows (Material shows the battery in its
/// corner, never in the list): `hidden` keeps its place in the list
pub fn move_shown(list: &[&'static str], id: &str, by: i32, hidden: &str) -> Vec<&'static str> {
    let at = list.iter().position(|w| *w == hidden);
    let shown: Vec<&'static str> = list.iter().copied().filter(|w| *w != hidden).collect();
    let mut out = move_by(&shown, id, by);
    if let Some(i) = at {
        out.insert(i.min(out.len()), list[i]);
    }
    out
}

pub fn to_value(list: &[&'static str]) -> Value {
    Value::Array(list.iter().map(|s| Value::from(*s)).collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn missing_is_todays_four_and_empty_is_none() {
        assert_eq!(parse(&Value::Null), ["battery", "weather", "event", "todos"]);
        assert_eq!(parse(&json!("battery")), ["battery", "weather", "event", "todos"]);
        assert!(parse(&json!([])).is_empty());
    }

    #[test]
    fn order_kept_unknown_and_repeats_dropped() {
        assert_eq!(parse(&json!(["todos", "media", "battery", "todos", 3, "weather"])), ["todos", "battery", "weather"]);
    }

    #[test]
    fn only_what_has_something_to_show() {
        let order = parse(&json!(["event", "battery", "weather"]));
        assert_eq!(shown(&order, |id| id != "battery"), ["event", "weather"]);
        assert!(shown(&[], |_| true).is_empty());
        assert_eq!(shown(&parse(&Value::Null), |_| true).len(), MAX);
    }

    #[test]
    fn turned_on_and_off_moved_up_and_down() {
        let l = parse(&json!(["weather", "event"]));
        assert_eq!(toggle(&l, "battery"), ["weather", "event", "battery"]);
        assert_eq!(toggle(&l, "weather"), ["event"]);
        assert_eq!(toggle(&l, "media"), ["weather", "event"]);
        assert_eq!(move_by(&l, "event", -1), ["event", "weather"]);
        assert_eq!(move_by(&l, "event", 1), ["weather", "event"]);
        assert_eq!(move_by(&l, "weather", -1), ["weather", "event"]);
        assert_eq!(move_by(&l, "todos", 1), ["weather", "event"]);
        assert_eq!(to_value(&l), json!(["weather", "event"]));
    }

    #[test]
    fn material_moves_skip_the_battery_in_its_corner() {
        let l = vec!["battery", "weather", "event", "todos"];
        assert_eq!(move_shown(&l, "event", -1, "battery"), vec!["battery", "event", "weather", "todos"]);
        assert_eq!(move_shown(&l, "weather", -1, "battery"), l);
        let l = vec!["weather", "battery", "event"];
        // (event moves above weather; the battery stays where it was)
        assert_eq!(move_shown(&l, "event", -1, "battery"), vec!["event", "battery", "weather"]);
        assert_eq!(move_shown(&["weather", "event"], "event", -1, "battery"), vec!["event", "weather"]);
    }
}
