//! The welcome card's steps (one card, start to finish, 29 Nov): the intro
//! (hello.slint), the look and light or dark (both picked in the card: a
//! look switch restarts the shell and the card comes back at this step), a
//! wallpaper, What Tessera offers, then Start using or Take a tour. Someone
//! who had Tessera before sees it once after updating to a new release
//! (bridges.rs welcome_due): the intro, What's new in it, then the choice;
//! their look and wallpaper aren't asked again. Plain logic: where you
//! are, what each step says, the wallpapers offered and which one is chosen,
//! and what each choice asks of the shell. Nothing here touches the system:
//! every change is a request through `Ask`, which the part sends to the
//! shell (`shell::ask`, bridges.rs). Tests use a recorder in its place.

use serde_json::{json, Value};

pub const STEPS: usize = 6;

/// The steps by name (their index)
pub const HELLO_STEP: usize = 0;
pub const LOOK_STEP: usize = 1;
pub const WALL_STEP: usize = 2;
pub const OFFERS_STEP: usize = 3;
pub const CHOICE_STEP: usize = 4;
/// What's new in this release (someone updating: after the intro)
pub const NEWS_STEP: usize = 5;

/// The steps in order: a new person's, someone updating's
const NEW_ORDER: [usize; 5] = [HELLO_STEP, LOOK_STEP, WALL_STEP, OFFERS_STEP, CHOICE_STEP];
const UPDATE_ORDER: [usize; 3] = [HELLO_STEP, NEWS_STEP, CHOICE_STEP];

/// One of "What Tessera offers": its id (the clip's file name), its name,
/// its Phosphor glyph and a line about it
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Offer {
    pub id: &'static str,
    pub name: &'static str,
    pub glyph: &'static str,
    pub text: &'static str,
}

pub const OFFERS: [Offer; 9] = [
    Offer { id: "looks", name: "Looks", glyph: "palette", text: "Two complete looks, Glass and Material, in light or dark, with your own colours. Switch any time." },
    Offer { id: "search", name: "Spotlight & search", glyph: "magnifying-glass", text: "Super and Space finds apps, files, settings and answers, and does sums and conversions as you type." },
    Offer { id: "assistant", name: "Assistant & voice", glyph: "sparkle", text: "Ask in words or out loud. It opens apps, sets timers and answers questions." },
    Offer { id: "island", name: "Island", glyph: "pill", text: "Music, timers, calls and transfers live at the top of the screen, and grow when you need them." },
    Offer { id: "windows", name: "Windows & spaces", glyph: "squares-four", text: "Spaces open and close as you use them: send a window to the next one, and see them all at once in the Overview." },
    Offer { id: "control", name: "Control Center", glyph: "sliders-horizontal", text: "Wi-Fi, Bluetooth, sound, brightness and Focus, one shortcut away." },
    Offer { id: "circle", name: "Circle to Search", glyph: "selection", text: "Circle anything on your screen to look it up, copy its text or translate it." },
    Offer { id: "notifications", name: "Notifications & sidebar", glyph: "bell", text: "Everything new in one place, and a sidebar for AI chats, notes and tools." },
    Offer { id: "privacy", name: "Privacy (local AI)", glyph: "shield-check", text: "AI runs on your own computer by default. Nothing leaves it unless you say so." },
];

/// What's new in this release (the same layout as What Tessera offers;
/// the id is the clip's file name)
pub const NEWS: [Offer; 5] = [
    Offer { id: "assistant", name: "The assistant & chat", glyph: "sparkle", text: "Ask in words or out loud, right in the middle of the screen. It opens apps, sets timers, answers, and keeps your chats in the sidebar." },
    Offer { id: "island", name: "The island", glyph: "pill", text: "Music, timers, calls and transfers at the top of the screen, with alerts that say what to do and buttons that fit." },
    Offer { id: "hold", name: "Voice & hold to ask", glyph: "microphone", text: "Hold Super and Space and Search becomes the assistant; speak, and it listens and answers out loud." },
    Offer { id: "tour", name: "A new welcome & tour", glyph: "hand-pointing", text: "This welcome, and a tour on the real desktop where the island guides you and lights up the keys as you press them." },
    Offer { id: "looks", name: "Glass, refined", glyph: "drop", text: "Glass is clearer and steadier: the blur, the edges and the light as you move things, in both light and dark." },
];

/// What a step asks of the shell (the part sends it; tests record it)
pub trait Ask {
    fn ask(&mut self, call: &'static str, args: Value);
}

/// Where you are in the card
#[derive(Clone, Debug, PartialEq)]
pub struct Flow {
    pub step: usize,
    /// the look the settings have now (the card switches it at once)
    pub look: String,
    /// Material's files are there (material/, beside the shell)
    pub material_available: bool,
    /// put away (Start using, Take a tour, Set up later)
    pub done: bool,
    /// the offer shown on "What Tessera offers"
    pub offer: usize,
    /// the last step's choice: true Take a tour
    pub tour: bool,
    /// someone updating: the intro, What's new, the choice
    pub update: bool,
}

impl Flow {
    pub fn new(look: &str, material_available: bool) -> Self {
        Self { step: 0, look: look.to_string(), material_available, done: false, offer: 0, tour: false, update: false }
    }

    /// Someone updating: the intro, What's new, the choice
    pub fn update(look: &str, material_available: bool) -> Self {
        Self { update: true, ..Self::new(look, material_available) }
    }

    /// At a step (the card back after a look switch's restart)
    pub fn at(look: &str, material_available: bool, step: usize) -> Self {
        let mut f = Self::new(look, material_available);
        f.step = if NEW_ORDER.contains(&step) { step } else if step >= STEPS { CHOICE_STEP } else { HELLO_STEP };
        f
    }

    fn order(&self) -> &'static [usize] {
        if self.update { &UPDATE_ORDER } else { &NEW_ORDER }
    }

    /// Where the step is in this flow (from 0) and how many steps it has
    pub fn place(&self) -> (usize, usize) {
        let o = self.order();
        (o.iter().position(|s| *s == self.step).unwrap_or(0), o.len())
    }

    /// Continue (Enter): the next step; on the last one, Enter takes the tour
    pub fn next(&mut self, a: &mut dyn Ask) {
        let (at, n) = self.place();
        if at + 1 < n {
            self.step = self.order()[at + 1];
            self.offer = 0;
        } else {
            self.choose(a, true);
        }
    }

    /// Back (Esc): false on the first step (where Esc puts it away for now)
    pub fn back(&mut self) -> bool {
        let (at, _) = self.place();
        if at == 0 {
            return false;
        }
        self.step = self.order()[at - 1];
        self.offer = 0;
        true
    }

    /// The list the two-column step shows (What Tessera offers, What's new)
    pub fn offers(&self) -> &'static [Offer] {
        if self.step == NEWS_STEP { &NEWS } else { &OFFERS }
    }

    /// The offer shown now
    pub fn offer_now(&self) -> &'static Offer {
        let l = self.offers();
        &l[self.offer.min(l.len() - 1)]
    }

    /// Set up later: put away (welcome.done; the tour is offered next time)
    pub fn later(&mut self, a: &mut dyn Ask) {
        if !self.done {
            self.done = true;
            a.ask("welcome.later", json!([]));
        }
    }

    /// The last step's choice: Take a tour, or Start using
    pub fn choose(&mut self, a: &mut dyn Ask, tour: bool) {
        if self.step == CHOICE_STEP && !self.done {
            self.tour = tour;
            self.done = true;
            a.ask("welcome.finish", json!([if tour { "tour" } else { "start" }]));
        }
    }

    /// A look picked in the card: the shell switches at once (it restarts
    /// into it, and the card comes back at this step); the same look: nothing
    pub fn pick_look(&mut self, a: &mut dyn Ask, look: &str) {
        let ok = look == "glass" || (look == "material" && self.material_available);
        if ok && look != self.look {
            self.look = look.to_string();
            a.ask("welcome.look", json!([look, self.step]));
        }
    }

    /// Light, dark or auto (applies at once)
    pub fn pick_mode(&self, a: &mut dyn Ask, mode: &str) {
        if ["light", "dark", "auto"].contains(&mode) {
            a.ask("welcome.mode", json!([mode]));
        }
    }

    /// One of the wallpapers offered (applies at once), or "own"
    pub fn pick_wall(&self, a: &mut dyn Ask, walls: &[Wall], id: &str) {
        if id == "own" {
            a.ask("welcome.pick", json!([]));
        } else if walls.iter().any(|w| w.id == id) {
            a.ask("welcome.wall", json!([id]));
        }
    }

    pub fn pick_offer(&mut self, i: usize) {
        if i < self.offers().len() {
            self.offer = i;
        }
    }

    /// Straight to "What Tessera offers" (the tour's finale card)
    pub fn to_offers(&mut self) {
        self.step = OFFERS_STEP;
    }

    pub fn title(&self) -> &'static str {
        ["Welcome to Tessera", "Make it yours", "Choose a wallpaper", "What Tessera offers", "Ready when you are", "What's new in Tessera 2026.12"][self.step.min(STEPS - 1)]
    }

    pub fn help(&self) -> &'static str {
        match self.step {
            HELLO_STEP => "A few quick choices, then a short look around. It all happens right here.",
            LOOK_STEP => "Pick a look, then light or dark. A new look takes a moment to switch to.",
            WALL_STEP => "Pick one of these, or a picture of your own.",
            OFFERS_STEP => "Pick one to see it in action.",
            NEWS_STEP => "Tessera's first major release. Pick one to see it in action.",
            _ => "Start using Tessera, or take a short tour of the real desktop. It takes about three minutes.",
        }
    }

    /// The looks offered (Material only where its files are)
    pub fn looks(&self) -> Vec<&'static str> {
        if self.material_available { vec!["glass", "material"] } else { vec!["glass"] }
    }
}

/// A wallpaper offered (Welcome.qml's walls)
#[derive(Clone, Debug, PartialEq)]
pub struct Wall {
    pub id: String,
    pub name: String,
    pub preview: String,
    /// a still picture
    pub path: String,
    /// Material's pair
    pub light: String,
    pub dark: String,
}

/// The Tahoe set through the day, three of its pictures, and Material's
/// light and dark pair where it's there
pub fn walls(tahoe: &str, material: &str, dark: bool) -> Vec<Wall> {
    let t = |n: &str| if tahoe.is_empty() { String::new() } else { format!("{tahoe}/tahoe-{n}.jpg") };
    let mut w = vec![Wall { id: "time".into(), name: "Through the day".into(), preview: t("dawn"), path: String::new(), light: String::new(), dark: String::new() }];
    for (id, name) in [("day", "Day"), ("dusk", "Dusk"), ("night", "Night")] {
        w.push(Wall { id: id.into(), name: name.into(), preview: t(id), path: t(id), light: String::new(), dark: String::new() });
    }
    if !material.is_empty() {
        w.push(Wall {
            id: "material".into(),
            name: "Material, light and dark".into(),
            preview: format!("{material}/material-{}.jpg", if dark { "dark" } else { "light" }),
            path: String::new(),
            light: format!("{material}/material-light.jpg"),
            dark: format!("{material}/material-dark.jpg"),
        });
    }
    w
}

fn s<'a>(c: &'a Value, k: &str, d: &'a str) -> &'a str {
    c[k].as_str().unwrap_or(d)
}

/// The settings show this wallpaper now (Welcome.isWall)
pub fn is_wall(cfg: &Value, w: &Wall) -> bool {
    let c = &cfg["wallpaper"];
    match w.id.as_str() {
        "time" => s(c, "dynamic", "off") == "time" && s(c, "dynamicFolder", "").is_empty(),
        "material" => s(c, "dynamic", "off") == "appearance" && s(c, "lightPath", "") == w.light && s(c, "darkPath", "") == w.dark,
        _ => s(c, "dynamic", "off") == "off" && s(c, "live", "").is_empty() && (s(c, "path", "") == w.path || (w.id == "dusk" && s(c, "path", "").is_empty())),
    }
}

/// A picture of your own: anything the list doesn't have (Welcome.ownWall)
pub fn own_wall(cfg: &Value, walls: &[Wall]) -> bool {
    let c = &cfg["wallpaper"];
    !walls.iter().any(|w| is_wall(cfg, w)) && (s(c, "dynamic", "off") != "off" || !s(c, "path", "").is_empty() || !s(c, "live", "").is_empty())
}

/// The light / dark / auto choice the settings have
pub fn mode(cfg: &Value) -> String {
    cfg["appearance"]["mode"].as_str().unwrap_or("dark").to_string()
}

/// Motion off (Reduce motion): no travel or fades
pub fn still(cfg: &Value) -> bool {
    cfg["appearance"]["reduceMotion"].as_bool().unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The mock: what would have been asked of the shell
    #[derive(Default)]
    struct Recorder(Vec<(String, Value)>);
    impl Ask for Recorder {
        fn ask(&mut self, call: &'static str, args: Value) {
            self.0.push((call.to_string(), args));
        }
    }

    #[test]
    fn five_steps_in_one_card_then_the_choice() {
        let mut a = Recorder::default();
        let mut f = Flow::new("glass", true);
        assert_eq!((f.step, f.title()), (HELLO_STEP, "Welcome to Tessera"));
        assert!(!f.back(), "nowhere to go back to: Esc puts it away for now");
        f.next(&mut a);
        assert_eq!((f.step, f.title()), (LOOK_STEP, "Make it yours"));
        f.next(&mut a);
        f.next(&mut a);
        assert_eq!((f.step, f.title()), (OFFERS_STEP, "What Tessera offers"));
        f.pick_offer(6);
        f.pick_offer(99);
        assert_eq!(OFFERS[f.offer].id, "circle");
        f.choose(&mut a, false);
        assert!(!f.done, "the choice is the last step's only");
        f.next(&mut a);
        assert_eq!((f.step, f.title()), (CHOICE_STEP, "Ready when you are"));
        assert!(a.0.is_empty(), "nothing asked before the end");
        f.choose(&mut a, false);
        assert!(f.done);
        assert_eq!(a.0, vec![("welcome.finish".to_string(), json!(["start"]))]);
        // (once only)
        f.next(&mut a);
        f.later(&mut a);
        assert_eq!(a.0.len(), 1);
        // Enter on the last step: the tour
        let mut b = Recorder::default();
        let mut g = Flow::at("glass", true, CHOICE_STEP);
        g.next(&mut b);
        assert_eq!(b.0, vec![("welcome.finish".to_string(), json!(["tour"]))]);
    }

    #[test]
    fn a_look_picked_in_the_card_switches_at_once_and_comes_back_here() {
        let mut a = Recorder::default();
        let mut f = Flow::at("glass", true, LOOK_STEP);
        f.pick_look(&mut a, "glass");
        assert!(a.0.is_empty(), "the look it has: nothing");
        f.pick_look(&mut a, "material");
        assert_eq!(a.0, vec![("welcome.look".to_string(), json!(["material", LOOK_STEP]))]);
        // (after the restart the card is at that step again)
        let back = Flow::at("material", true, LOOK_STEP);
        assert_eq!((back.step, back.look.as_str()), (LOOK_STEP, "material"));
        // Material's files missing: not offered, not switched to
        let mut b = Recorder::default();
        let mut g = Flow::at("glass", false, LOOK_STEP);
        assert_eq!(g.looks(), vec!["glass"]);
        g.pick_look(&mut b, "material");
        assert!(b.0.is_empty());
        assert_eq!(Flow::at("glass", true, 99).step, CHOICE_STEP);
    }

    #[test]
    fn someone_updating_sees_the_intro_whats_new_then_the_choice() {
        let mut a = Recorder::default();
        let mut f = Flow::update("material", true);
        assert_eq!((f.step, f.place()), (HELLO_STEP, (0, 3)));
        f.next(&mut a);
        assert_eq!((f.step, f.title(), f.place()), (NEWS_STEP, "What's new in Tessera 2026.12", (1, 3)));
        assert_eq!(f.offers().len(), NEWS.len());
        f.pick_offer(4);
        assert_eq!(f.offer_now().id, "looks");
        f.pick_offer(8);
        assert_eq!(f.offer_now().id, "looks", "only the news");
        f.next(&mut a);
        assert_eq!((f.step, f.place()), (CHOICE_STEP, (2, 3)));
        assert!(a.0.is_empty(), "no look, no wallpaper: their settings untouched");
        assert!(f.back());
        assert_eq!(f.step, NEWS_STEP);
        f.next(&mut a);
        f.choose(&mut a, true);
        assert_eq!(a.0, vec![("welcome.finish".to_string(), json!(["tour"]))]);
        // a new person's flow is the whole one
        let n = Flow::new("glass", true);
        assert_eq!(n.place(), (0, 5));
        assert!(NEWS.iter().all(|o| !o.text.is_empty() && !crate::icons::glyph(o.glyph).is_empty()));
    }

    #[test]
    fn later_puts_it_away() {
        let mut a = Recorder::default();
        let mut f = Flow::new("glass", true);
        f.later(&mut a);
        assert_eq!(a.0, vec![("welcome.later".to_string(), json!([]))]);
        let mut h = Flow::new("glass", true);
        h.to_offers();
        assert_eq!(h.step, OFFERS_STEP);
        assert!(OFFERS.iter().all(|o| !o.text.is_empty() && !crate::icons::glyph(o.glyph).is_empty()));
    }

    #[test]
    fn choices_go_to_the_shell_never_the_system() {
        let mut a = Recorder::default();
        let f = Flow::new("glass", true);
        let w = walls("/s/tahoe", "/m", true);
        f.pick_mode(&mut a, "auto");
        f.pick_mode(&mut a, "sepia");
        f.pick_wall(&mut a, &w, "dusk");
        f.pick_wall(&mut a, &w, "../../etc/passwd");
        f.pick_wall(&mut a, &w, "own");
        assert_eq!(
            a.0,
            vec![("welcome.mode".to_string(), json!(["auto"])), ("welcome.wall".to_string(), json!(["dusk"])), ("welcome.pick".to_string(), json!([]))]
        );
    }

    #[test]
    fn the_wallpapers_and_which_is_chosen() {
        let w = walls("/s/tahoe", "/m", false);
        assert_eq!(w.iter().map(|x| x.id.as_str()).collect::<Vec<_>>(), vec!["time", "day", "dusk", "night", "material"]);
        assert_eq!(w[0].preview, "/s/tahoe/tahoe-dawn.jpg");
        assert_eq!(w[4].preview, "/m/material-light.jpg");
        assert_eq!(walls("", "", true).len(), 4);
        // defaults: the still dusk picture
        let cfg = json!({});
        assert!(is_wall(&cfg, &w[2]));
        assert!(!own_wall(&cfg, &w));
        let cfg = json!({"wallpaper": {"dynamic": "time", "dynamicFolder": ""}});
        assert!(is_wall(&cfg, &w[0]) && !is_wall(&cfg, &w[2]));
        let cfg = json!({"wallpaper": {"dynamic": "appearance", "lightPath": "/m/material-light.jpg", "darkPath": "/m/material-dark.jpg"}});
        assert!(is_wall(&cfg, &w[4]));
        let cfg = json!({"wallpaper": {"path": "/home/me/cat.png"}});
        assert!(own_wall(&cfg, &w));
        let cfg = json!({"wallpaper": {"path": "/s/tahoe/tahoe-night.jpg"}});
        assert!(is_wall(&cfg, &w[3]) && !own_wall(&cfg, &w));
        assert_eq!(mode(&json!({})), "dark");
        assert!(!still(&json!({})));
    }
}
