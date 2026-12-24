//! Which window pictures stay between two openings (Thumbs' `keep`), which go,
//! and which are taken (24 Dec: every opening of the Overview showed the
//! apps' icons first, then the pictures). In memory only.

use crate::services::clients::Client;
use std::collections::HashMap;

/// How much of a picture may be cut off to fill its window's new shape
/// (`image-fit: cover`, never stretched): 2.5 leaves two fifths of it. A
/// window tiled from full to half stays under it, so it keeps its picture
const CROP: f32 = 2.5;

/// A window there is
#[derive(Clone, Debug, PartialEq)]
pub struct Win {
    pub address: String,
    pub pid: i64,
    pub size: (i32, i32),
    /// its display (Hyprland's number)
    pub monitor: i32,
    /// on a space, so the Overview shows it (as its `place`)
    pub on_space: bool,
}

impl Win {
    pub fn of(c: &Client) -> Self {
        Self { address: c.address.clone(), pid: c.pid, size: c.size, monitor: c.monitor, on_space: c.workspace.id > 0 && c.size.0 > 0 && c.size.1 > 0 && !c.hidden }
    }
}

/// A picture there is
#[derive(Clone, Debug)]
pub struct Kept<'a> {
    pub address: &'a str,
    /// its window's process (Hyprland gives a closed window's address to a later one)
    pub pid: i64,
    pub size: (u32, u32),
    /// the opening it was last shown in (0: never, taken ahead)
    pub shown: u64,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum When {
    /// as it opens: every picture kept is taken again
    Opening,
    /// while it shows: nothing shown is dropped but windows gone
    Open,
    /// while it's closed: held to the cap; windows without a picture are taken
    Closed,
}

#[derive(Debug, Default, PartialEq)]
pub struct Plan {
    pub drop: Vec<String>,
    pub take: Vec<String>,
}

/// Whether a picture can stand in for its window's shape now
fn fits(picture: (u32, u32), window: (i32, i32)) -> bool {
    if picture.0 == 0 || picture.1 == 0 || window.0 <= 0 || window.1 <= 0 {
        return false;
    }
    let k = (picture.0 as f32 / picture.1 as f32) / (window.0 as f32 / window.1 as f32);
    k.max(1.0 / k) <= CROP
}

/// `tried`: the windows a picture was taken of, or couldn't be (address ->
/// process): not taken ahead again, also once the cap dropped it
pub fn plan(kept: &[Kept], wins: &[Win], tried: &HashMap<String, i64>, when: When, cap: usize) -> Plan {
    let by: HashMap<&str, &Win> = wins.iter().map(|w| (w.address.as_str(), w)).collect();
    let mut p = Plan::default();
    let mut stay: Vec<&Kept> = Vec::new();
    for k in kept {
        let ok = by.get(k.address).is_some_and(|w| w.pid == k.pid && (when != When::Opening || fits(k.size, w.size)));
        if ok {
            stay.push(k);
        } else {
            p.drop.push(k.address.to_string());
        }
    }
    match when {
        When::Opening => p.take = stay.iter().map(|k| k.address.to_string()).collect(),
        When::Open => {}
        When::Closed => {
            // (the last shown first; the rest goes once the cap is full)
            stay.sort_by(|a, b| b.shown.cmp(&a.shown).then(a.address.cmp(b.address)));
            let mut bytes = 0usize;
            stay.retain(|k| {
                bytes = bytes.saturating_add(k.size.0 as usize * k.size.1 as usize * 4);
                if bytes > cap {
                    p.drop.push(k.address.to_string());
                }
                bytes <= cap
            });
            p.take = wins.iter().filter(|w| w.on_space && tried.get(&w.address) != Some(&w.pid) && !stay.iter().any(|k| k.address == w.address)).map(|w| w.address.clone()).collect();
        }
    }
    p
}

#[cfg(test)]
mod tests {
    use super::*;

    fn win(a: &str, pid: i64, size: (i32, i32)) -> Win {
        Win { address: a.into(), pid, size, monitor: 0, on_space: true }
    }
    fn pic(a: &str, pid: i64, size: (u32, u32), shown: u64) -> Kept<'_> {
        Kept { address: a, pid, size, shown }
    }
    const MB: usize = 1 << 20;

    #[test]
    fn an_opening_takes_every_kept_picture_again() {
        let wins = [win("a", 1, (1600, 900)), win("b", 2, (800, 900)), win("new", 3, (800, 900))];
        let kept = [pic("a", 1, (160, 90), 1), pic("b", 2, (80, 90), 1)];
        // (the new one has none to replace: `ask` takes it as ever; the cap waits for the close)
        assert_eq!(plan(&kept, &wins, &HashMap::new(), When::Opening, 0), Plan { drop: vec![], take: vec!["a".into(), "b".into()] });
        assert_eq!(plan(&kept, &wins, &HashMap::new(), When::Open, 0), Plan::default());
    }

    #[test]
    fn gone_windows_lose_theirs_also_when_the_address_is_used_again() {
        let wins = [win("a", 9, (1600, 900))];
        let kept = [pic("a", 1, (160, 90), 1), pic("b", 2, (80, 90), 1)];
        for when in [When::Opening, When::Open, When::Closed] {
            assert_eq!(plan(&kept, &wins, &HashMap::new(), when, MB).drop, vec!["a", "b"]);
        }
        // (the window that has the address now is a new one: taken ahead)
        assert_eq!(plan(&kept, &wins, &HashMap::from([("a".into(), 1)]), When::Closed, MB).take, vec!["a"]);
    }

    #[test]
    fn a_new_shape_is_cropped_or_dropped_never_kept_too_long() {
        // tiled from full to half: its picture still stands in for it
        assert!(fits((160, 90), (800, 900)));
        // a wide window made a narrow column: too little of it would show
        assert!(!fits((160, 90), (500, 900)));
        assert!(!fits((0, 90), (500, 900)) && !fits((160, 90), (0, 0)));
        let (wins, kept) = ([win("a", 1, (500, 900))], [pic("a", 1, (160, 90), 1)]);
        assert_eq!(plan(&kept, &wins, &HashMap::new(), When::Opening, MB), Plan { drop: vec!["a".into()], take: vec![] });
        // (not while it shows: it would go blank)
        assert!(plan(&kept, &wins, &HashMap::new(), When::Open, MB).drop.is_empty());
    }

    #[test]
    fn closed_the_oldest_shown_go_over_the_cap() {
        // 512x512: 1 MB each
        let wins = [win("a", 1, (900, 900)), win("b", 1, (900, 900)), win("c", 1, (900, 900)), win("d", 1, (900, 900))];
        let kept = [pic("d", 1, (512, 512), 0), pic("a", 1, (512, 512), 1), pic("b", 1, (512, 512), 3), pic("c", 1, (512, 512), 2)];
        let tried: HashMap<String, i64> = ["a", "b", "c", "d"].iter().map(|a| (a.to_string(), 1)).collect();
        // (and what the cap dropped isn't taken ahead again, over and over)
        assert_eq!(plan(&kept, &wins, &tried, When::Closed, 2 * MB), Plan { drop: vec!["a".into(), "d".into()], take: vec![] });
        assert!(plan(&kept, &wins, &tried, When::Closed, 4 * MB).drop.is_empty());
    }

    #[test]
    fn a_window_without_a_picture_is_taken_ahead_once() {
        let mut aside = win("m", 4, (800, 600));
        aside.on_space = false;
        let wins = [win("a", 1, (1600, 900)), win("new", 2, (800, 600)), win("failed", 3, (800, 600)), aside];
        let kept = [pic("a", 1, (160, 90), 1)];
        let tried = HashMap::from([("a".to_string(), 1), ("failed".to_string(), 3)]);
        assert_eq!(plan(&kept, &wins, &tried, When::Closed, MB), Plan { drop: vec![], take: vec!["new".into()] });
        // (none while it's open: `ask` takes what's shown)
        assert!(plan(&kept, &wins, &tried, When::Open, MB).take.is_empty());
    }
}
