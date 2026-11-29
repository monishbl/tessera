//! How an island alert with actions fits (29 Nov, "make this proper": the
//! layout suggestion's title was cut, its subtitle wrapped and "Not now"
//! wrapped alone onto a second row). One rule for every alert, here:
//!
//! - the title shows whole: the open island widens for it (and for its
//!   actions), from 392 px up to its max; only past that is it cut;
//! - the subtitle is at most two lines (the alert component's);
//! - the actions sit inline, trailing on the title's row and centred on it,
//!   when they fit beside a text column of at least 200 px within the max
//!   (30 Nov, "fix this", "2 rows when needed, 1 row when needed": a lone
//!   "Show screen" or "Connect" on a row of its own left a band of empty
//!   space), so the alert is one compact row (`plan`);
//! - else they sit in ONE row under the title and subtitle, at most three,
//!   evenly sized: the primary at the right, then the secondary, then the
//!   quiet ones ("Not now"); what doesn't fit is dropped, the least
//!   important first, never wrapped onto a row of its own (the alert's
//!   close button still dismisses it);
//! - one style per role (primary, secondary, quiet) in each look
//!   (island-media.slint's AlertButton).
//!
//! Text is measured roughly here (Rust has no fonts' metrics): close enough
//! to choose the island's width and the buttons; Slint still elides
//! whatever's longer than it guessed.

/// The open island's width for alerts: at least, and at most
pub const MIN_W: f32 = 392.0;
pub const MAX_W: f32 = 560.0;
/// the alert's padding (the open island's body: 18 px each side)
pub const PAD: f32 = 18.0;
/// where the title starts: the glyph (44) and its gap (14)
pub const TEXT_X: f32 = 58.0;
/// the action row: the buttons' gap, their label's padding, size and most
pub const GAP: f32 = 8.0;
pub const BTN_PAD: f32 = 16.0;
pub const BTN_PX: f32 = 13.0;
pub const MAX_ACTS: usize = 3;
/// a button's least width (one alone isn't a bar across the row: as wide
/// as its row's widest label, at least this, right-aligned)
pub const MIN_BTN: f32 = 112.0;
/// the title's size (15 px semibold), the gap before trailing rings
pub const TITLE_PX: f32 = 15.0;

/// Roughly how wide `s` is at `px` (Inter-like proportions; semibold a
/// little wider)
pub fn text_w(s: &str, px: f32, bold: bool) -> f32 {
    let em: f32 = s
        .chars()
        .map(|c| match c {
            'i' | 'l' | 'j' | '.' | ',' | '\'' | '!' | '|' | ':' | ';' | '’' => 0.27,
            ' ' => 0.28,
            'f' | 't' | 'r' | 'I' | '(' | ')' | '-' => 0.36,
            'm' | 'w' | 'M' | 'W' | '…' => 0.86,
            '0'..='9' => 0.6,
            c if c.is_ascii_uppercase() => 0.68,
            c if c.is_ascii_lowercase() => 0.56,
            _ => 0.62,
        })
        .sum();
    em * px * if bold { 1.05 } else { 1.0 }
}

/// An action's role: its style, and how much it matters when they don't all fit
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Role {
    Primary = 0,
    Secondary = 1,
    Quiet = 2,
}

impl Role {
    pub fn index(self) -> i32 {
        self as i32
    }
}

/// One of an alert's actions: its label, what the island sends back for it
/// ("1", "2", "more <i>") and its role
#[derive(Clone, Debug, PartialEq)]
pub struct Act {
    pub label: String,
    pub key: String,
    pub role: Role,
}

/// Words that say no (they're quiet wherever they come)
fn declines(label: &str) -> bool {
    let l = label.trim().to_lowercase();
    ["not now", "later", "cancel", "dismiss", "ignore", "don't", "no thanks", "close", "skip"].iter().any(|w| l.starts_with(w))
}

/// An alert's actions in order of importance (its `action`, `action2`, then
/// its `more`), each with its role: the first is the primary, the second
/// the secondary, the rest quiet; a decline ("Not now") is quiet wherever
/// it is
pub fn acts(action: &str, action2: &str, more: &[String]) -> Vec<Act> {
    let mut v: Vec<(String, String)> = Vec::new();
    if !action.is_empty() {
        v.push((action.to_string(), "1".into()));
    }
    if !action2.is_empty() {
        v.push((action2.to_string(), "2".into()));
    }
    for (i, m) in more.iter().enumerate() {
        if !m.is_empty() {
            v.push((m.clone(), format!("more {i}")));
        }
    }
    let mut out: Vec<Act> = Vec::new();
    let mut rank = 0;
    for (label, key) in v {
        let role = if declines(&label) {
            Role::Quiet
        } else {
            let r = match rank {
                0 => Role::Primary,
                1 => Role::Secondary,
                _ => Role::Quiet,
            };
            rank += 1;
            r
        };
        out.push(Act { label, key, role });
    }
    // (most important first: by role, then as given)
    out.sort_by_key(|a| a.role);
    out
}

/// A button's least width: its label and padding
pub fn button_w(label: &str) -> f32 {
    text_w(label, BTN_PX, true) + 2.0 * BTN_PAD
}

/// The row's width, all `n` buttons as wide as the widest of them
fn row_need(acts: &[Act]) -> f32 {
    let n = acts.len();
    if n == 0 {
        return 0.0;
    }
    btn_size(acts) * n as f32 + GAP * (n - 1) as f32
}

/// Each button's width in a row of these: the widest label's, at least MIN_BTN
fn btn_size(acts: &[Act]) -> f32 {
    acts.iter().map(|a| button_w(&a.label)).fold(MIN_BTN, f32::max)
}

/// The width of each of these buttons (they're evenly sized) in a row `row`
/// px wide: the widest label's, at least MIN_BTN, never past an even share
pub fn btn_w(acts: &[Act], row: f32) -> f32 {
    let n = acts.len().max(1) as f32;
    btn_size(acts).min((row - GAP * (n - 1.0)) / n).floor()
}

/// How an alert with actions is laid out (30 Nov, "2 rows when needed, 1 row
/// when needed"): its actions inline, trailing on the title's row and centred
/// on it, when they fit beside a text column of at least MIN_TEXT within the
/// island's max (most one-action alerts, short two-action ones); else on a
/// row of their own underneath, right-aligned, evenly sized
#[derive(Clone, Debug, PartialEq)]
pub struct Plan {
    pub inline: bool,
    /// the open island's width it wants (MIN_W..MAX_W)
    pub w: f32,
    /// the actions shown, in the order drawn, and each one's width
    pub shown: Vec<Act>,
    pub widths: Vec<f32>,
    /// the subtitle's lines (1 or 2) in the text column at that width
    pub sub_lines: u8,
}

/// the text column's least width beside inline actions
pub const MIN_TEXT: f32 = 200.0;
/// the subtitle's size (Theme.small)
pub const SUB_PX: f32 = 12.0;

/// The inline actions' width: each its label's (at least INLINE_MIN), the
/// gaps between, and the gap before them
fn inline_row(shown: &[Act]) -> f32 {
    if shown.is_empty() {
        return 0.0;
    }
    INLINE_GAP + shown.iter().map(inline_w).sum::<f32>() + GAP * (shown.len() - 1) as f32
}

/// What's after the text on the title's row: the rings (`trailing`) and,
/// inline, the actions
fn trail(trailing: f32, inline_acts: f32) -> f32 {
    let t = trailing + inline_acts + if trailing > 0.0 && inline_acts > 0.0 { 6.0 } else { 0.0 };
    if t > 0.0 {
        14.0 + t
    } else {
        0.0
    }
}

/// An alert's layout on its own: inline or underneath, and the width it wants
pub fn plan(title: &str, subtitle: &str, trailing: f32, acts: &[Act]) -> Plan {
    let (shown, _) = fit(acts, row_w(MAX_W));
    let title_w = text_w(title, TITLE_PX, true);
    let base = 2.0 * PAD + TEXT_X + 6.0;
    // inline: the title whole beside them (or, when it couldn't be whole
    // anyway, the least text column) within the max
    let tr_in = trail(trailing, inline_row(&shown));
    let whole_inline = base + title_w.max(MIN_TEXT) + tr_in <= MAX_W;
    let whole_below = base + title_w + trail(trailing, 0.0) <= MAX_W;
    let inline = !shown.is_empty() && (whole_inline || (!whole_below && base + MIN_TEXT + tr_in <= MAX_W));
    let w = if shown.is_empty() || inline {
        base + title_w.max(if inline { MIN_TEXT } else { 0.0 }) + tr_in
    } else {
        (base + title_w + trail(trailing, 0.0)).max(2.0 * PAD + TEXT_X + row_need(&shown))
    }
    .clamp(MIN_W, MAX_W)
    .ceil();
    place(subtitle, trailing, &shown, inline, w)
}

/// The same alert in an island `w` wide (the widest of the alerts shown):
/// its actions' widths and the subtitle's lines there
pub fn place(subtitle: &str, trailing: f32, shown: &[Act], inline: bool, w: f32) -> Plan {
    let inline = inline && !shown.is_empty();
    let widths: Vec<f32> = if inline { shown.iter().map(inline_w).collect() } else { vec![btn_w(shown, row_w(w)); shown.len()] };
    let text_col = w - 2.0 * PAD - TEXT_X - trail(trailing, if inline { inline_row(shown) } else { 0.0 });
    let sub_lines = if text_w(subtitle, SUB_PX, false) > text_col.max(1.0) { 2 } else { 1 };
    Plan { inline, w, shown: shown.to_vec(), widths, sub_lines }
}

/// The open island's width for an alert (plan's)
pub fn island_w(title: &str, trailing: f32, acts: &[Act]) -> f32 {
    plan(title, "", trailing, acts).w
}

/// the gap before inline actions, and an inline action's least width
pub const INLINE_GAP: f32 = 12.0;
pub const INLINE_MIN: f32 = 84.0;

/// An inline action's width: its label's, at least INLINE_MIN
pub fn inline_w(a: &Act) -> f32 {
    button_w(&a.label).max(INLINE_MIN).ceil()
}

/// The alert's height: its row (52, 60 with a picture; a two-line subtitle
/// 8 more), and the action row underneath when they're not inline
pub fn alert_h(p: &Plan, picture: bool) -> f32 {
    (if picture { 60.0 } else { 52.0 }) + if p.sub_lines > 1 { 8.0 } else { 0.0 } + if !p.shown.is_empty() && !p.inline { 40.0 } else { 0.0 }
}

/// The action row's width in an island `w` wide (under the title)
pub fn row_w(w: f32) -> f32 {
    w - 2.0 * PAD - TEXT_X
}

/// The actions that fit a row `row` px wide, evenly sized, at most three,
/// the least important dropped first (the primary always stays), in the
/// order they're drawn: quiet ones left, the secondary, the primary right.
/// Also how many were dropped.
pub fn fit(acts: &[Act], row: f32) -> (Vec<Act>, usize) {
    let mut keep: Vec<Act> = acts.iter().take(MAX_ACTS).cloned().collect();
    while keep.len() > 1 && row_need(&keep) > row {
        keep.pop();
    }
    let dropped = acts.len() - keep.len();
    keep.reverse();
    (keep, dropped)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn layout() -> Vec<Act> {
        acts("Arrange", "Save as layout", &["Not now".to_string()])
    }

    #[test]
    fn roles_by_order_and_declines_quiet() {
        let a = layout();
        assert_eq!(a.iter().map(|x| (x.label.as_str(), x.role)).collect::<Vec<_>>(), vec![("Arrange", Role::Primary), ("Save as layout", Role::Secondary), ("Not now", Role::Quiet)]);
        assert_eq!(a.iter().map(|x| x.key.as_str()).collect::<Vec<_>>(), vec!["1", "2", "more 0"]);
        // (cool down / not now: the second is a decline, quiet)
        let c = acts("Cool down", "Not now", &[]);
        assert_eq!(c[1].role, Role::Quiet);
        // (only `more`: the first is the primary, as the recorder's Open)
        let r = acts("", "", &["Open".to_string(), "Show in folder".to_string()]);
        assert_eq!((r[0].role, r[1].role), (Role::Primary, Role::Secondary));
        assert_eq!(r[0].key, "more 0");
        // ("Don't show again" after a primary: quiet)
        let p = acts("Review", "", &["Don't show again".to_string()]);
        assert_eq!(p[1].role, Role::Quiet);
        assert!(acts("", "", &[]).is_empty());
    }

    #[test]
    fn the_layout_suggestion_fits_one_row() {
        let a = layout();
        let w = island_w("Arrange these 3 apps?", 0.0, &a);
        assert!((MIN_W..=MAX_W).contains(&w));
        let (shown, dropped) = fit(&a, row_w(w));
        assert_eq!(dropped, 0);
        // drawn: quiet, secondary, primary (the primary at the right)
        assert_eq!(shown.iter().map(|x| x.label.as_str()).collect::<Vec<_>>(), vec!["Not now", "Save as layout", "Arrange"]);
    }

    #[test]
    fn the_island_widens_for_a_long_title() {
        let short = island_w("Charging", 0.0, &[]);
        assert_eq!(short, MIN_W);
        let long = island_w("Arrange Firefox, Visual Studio Code and Kitty side by side?", 0.0, &[]);
        assert!(long > MIN_W);
        assert!(long <= MAX_W);
        // (wide enough for the title whole, when that's within the max)
        let t = "Time's up for Visual Studio Code";
        let w = island_w(t, 0.0, &[]);
        assert!(w >= 2.0 * PAD + TEXT_X + text_w(t, TITLE_PX, true));
        // trailing rings take room too
        assert!(island_w(t, 102.0, &[]) > w);
    }

    #[test]
    fn never_wider_than_the_max() {
        let t = "A very very very very long title that could never fit in the island at all, however wide";
        assert_eq!(island_w(t, 0.0, &[]), MAX_W);
    }

    #[test]
    fn the_least_important_drops_when_they_dont_fit() {
        let a = acts("Mark all as read", "Open", &["Snooze for an hour".to_string(), "Settings".to_string()]);
        // (four: at most three)
        let (shown, dropped) = fit(&a, 10_000.0);
        assert_eq!(shown.len(), 3);
        assert_eq!(dropped, 1);
        // a narrow row: the quiet ones go first, the primary stays
        let (shown, dropped) = fit(&a, 260.0);
        assert!(shown.len() < 3, "{shown:?}");
        assert_eq!(dropped, a.len() - shown.len());
        assert_eq!(shown.last().unwrap().label, "Mark all as read");
        let (shown, _) = fit(&a, 10.0);
        assert_eq!(shown.len(), 1);
        assert_eq!(shown[0].role, Role::Primary);
    }

    #[test]
    fn evenly_sized_row_needs_the_widest() {
        let a = acts("OK", "Show in folder", &[]);
        let need = 2.0 * button_w("Show in folder") + GAP;
        assert!(fit(&a, need).1 == 0);
        assert_eq!(fit(&a, need - 1.0).1, 1);
    }

    #[test]
    fn a_lone_button_isnt_a_bar() {
        let a = acts("Open", "", &[]);
        // (one: inline now, at its own width, never a bar across the alert)
        let p = plan("SanDisk Ultra", "Drive connected", 0.0, &a);
        assert!(p.inline);
        assert_eq!(p.widths, vec![INLINE_MIN]);
        assert_eq!(btn_w(&a, row_w(MIN_W)), MIN_BTN);
        // evenly sized: each the widest's width, within an even share
        let b = layout();
        let w = island_w("Arrange these 3 apps?", 0.0, &b);
        let bw = btn_w(&b, row_w(w));
        assert!(bw >= button_w("Save as layout").floor());
        assert!(3.0 * bw + 2.0 * GAP <= row_w(w) + 0.5);
    }

    #[test]
    fn dropped_ones_dont_widen_the_island() {
        // four actions: what's dropped doesn't count towards the width
        let a = acts("Mark all as read", "Open", &["Snooze for an hour".to_string(), "Settings".to_string()]);
        let (shown, _) = fit(&a, row_w(MAX_W));
        let w = island_w("12 notifications", 0.0, &a);
        assert!(w <= MAX_W);
        assert!(w >= 2.0 * PAD + TEXT_X + row_need(&shown) - 1.0);
        assert!(shown.len() < a.len());
    }

    #[test]
    fn one_row_when_it_fits() {
        // the earbuds: Connect beside "realme TechLife Buds T100", one compact row
        let p = plan("realme TechLife Buds T100", "Paired with this computer, not connected", 0.0, &acts("Connect", "", &[]));
        assert!(p.inline, "{p:?}");
        assert_eq!(alert_h(&p, true), 60.0 + if p.sub_lines > 1 { 8.0 } else { 0.0 });
        // the phone: Show screen beside "realme GT NEO 3T"
        let p = plan("realme GT NEO 3T", "100% battery", 0.0, &acts("Show screen", "", &[]));
        assert!(p.inline);
        assert_eq!(p.sub_lines, 1);
        assert_eq!(alert_h(&p, false), 52.0);
        assert!(p.w >= 2.0 * PAD + TEXT_X + text_w("realme GT NEO 3T", TITLE_PX, true) + INLINE_GAP + inline_w(&p.shown[0]));
        // a short two-action one: Restart now and Later beside "Update ready"
        let p = plan("Update ready", "Restart Tessera to finish · about a minute", 0.0, &acts("Restart now", "Later", &[]));
        assert!(p.inline, "{p:?}");
        assert_eq!(p.shown.iter().map(|a| a.label.as_str()).collect::<Vec<_>>(), vec!["Later", "Restart now"]);
        assert!(p.w <= MAX_W);
        // a lone short button keeps its least width
        assert_eq!(inline_w(&acts("Open", "", &[])[0]), INLINE_MIN);
    }

    #[test]
    fn two_rows_when_it_doesnt() {
        // the layout suggestion's three: underneath, evenly sized
        let p = plan("Arrange these 3 apps?", "Firefox, Code and Kitty", 0.0, &layout());
        assert!(!p.inline);
        assert_eq!(p.shown.len(), 3);
        assert!(p.widths.iter().all(|w| *w == p.widths[0]));
        assert_eq!(alert_h(&p, false), 92.0);
        // a long device name and a long action: no room for both on one row
        let p = plan("Bose QuietComfort Ultra Earbuds (2nd generation)", "Paired with this computer, not connected", 0.0, &acts("Connect and play here", "", &[]));
        assert!(!p.inline, "{p:?}");
        // no actions: neither
        let p = plan("Charging", "64% · on power", 34.0, &[]);
        assert!(!p.inline);
        assert_eq!(alert_h(&p, false), 52.0);
    }

    #[test]
    fn inline_keeps_a_readable_text_column() {
        for (t, a) in [("realme TechLife Buds T100", acts("Connect", "", &[])), ("Update ready", acts("Restart now", "Later", &[])), ("Send to Gemini?", acts("Send", "Not now", &[]))] {
            let p = plan(t, "", 0.0, &a);
            if p.inline {
                let col = p.w - 2.0 * PAD - TEXT_X - 14.0 - inline_row(&p.shown);
                assert!(col >= MIN_TEXT - 0.5, "{t}: {col}");
            }
        }
    }

    #[test]
    fn a_long_subtitle_takes_two_lines() {
        let p = plan("Maya's earbuds", "Paired with this computer, not connected · keep the case open nearby to connect", 0.0, &acts("Connect", "", &[]));
        assert_eq!(p.sub_lines, 2);
        assert_eq!(alert_h(&p, false), 60.0);
    }

    #[test]
    fn widths_are_sane() {
        assert!(text_w("Arrange", 13.0, true) > text_w("Arrange", 13.0, false));
        assert!(text_w("mmm", 13.0, false) > text_w("iii", 13.0, false));
        assert_eq!(text_w("", 15.0, true), 0.0);
    }
}
