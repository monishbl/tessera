//! The window's keyboard shortcuts, as one table (main.rs turns GDK's keys
//! into `Key` and does what comes back). Taken before the page or the
//! address field sees them. The address field's own keys while it's being
//! edited (Esc, Up, Down, Enter on a suggestion) are main.rs's, first.

/// A key, as far as the shortcuts care
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Key {
    /// a letter, lower case
    Char(char),
    /// a digit on the main row
    Digit(u8),
    Tab,
    PageUp,
    PageDown,
    Escape,
    Space,
    Left,
    Right,
    F5,
    F6,
    Other,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Mods {
    pub ctrl: bool,
    pub shift: bool,
    pub alt: bool,
}

/// What the window is like now
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Ctx {
    /// the address field is being edited
    pub editing: bool,
    /// the page is full screen (Esc is WebKit's then: it leaves it)
    pub fullscreen: bool,
    /// the address field takes typing (browsing, Lens)
    pub editable: bool,
    /// Quick Look: Space closes too
    pub quicklook: bool,
    /// this window has tabs (plain browsing only)
    pub tabs: bool,
    /// it can be kept open (plain browsing only)
    pub can_keep: bool,
    /// it's kept open: Esc no longer closes it
    pub kept: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Close,
    Edit,
    CloseTab,
    NewTab,
    NextTab,
    PrevTab,
    /// Ctrl+1…9 (9: the last)
    Tab(u8),
    Back,
    Forward,
    Reload,
    ToggleKeep,
}

/// The shortcut for a key, here and now (None: the page or the field has it)
pub fn action(key: Key, m: Mods, c: Ctx) -> Option<Action> {
    use Action::*;
    let plain = !m.ctrl && !m.alt;
    let ctrl = m.ctrl && !m.alt;
    match key {
        // (kept: Esc no longer closes; full screen: WebKit's Esc leaves it)
        Key::Escape if !c.fullscreen && !c.kept && !c.editing => Some(Close),
        Key::Space if c.quicklook && plain && !m.shift => Some(Close),
        Key::Char('l') if ctrl && c.editable => Some(Edit),
        Key::F6 if c.editable => Some(Edit),
        Key::Char('d') if m.alt && !m.ctrl && c.editable => Some(Edit),
        Key::Char('w') if ctrl => Some(if c.tabs { CloseTab } else { Close }),
        Key::Char('t') if ctrl && c.tabs => Some(NewTab),
        Key::Tab if ctrl && c.tabs => Some(if m.shift { PrevTab } else { NextTab }),
        Key::PageDown if ctrl && !m.shift && c.tabs => Some(NextTab),
        Key::PageUp if ctrl && !m.shift && c.tabs => Some(PrevTab),
        Key::Digit(n @ 1..=9) if ctrl && !m.shift && c.tabs => Some(Tab(n)),
        Key::Char('k') if ctrl && !m.shift && c.can_keep => Some(ToggleKeep),
        Key::Left if m.alt && !m.ctrl => Some(Back),
        Key::Right if m.alt && !m.ctrl => Some(Forward),
        Key::F5 => Some(Reload),
        Key::Char('r') if ctrl && !c.editing => Some(Reload),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use Action::*;

    const CTRL: Mods = Mods { ctrl: true, shift: false, alt: false };
    const CTRL_SHIFT: Mods = Mods { ctrl: true, shift: true, alt: false };
    const ALT: Mods = Mods { ctrl: false, shift: false, alt: true };
    const NONE: Mods = Mods { ctrl: false, shift: false, alt: false };

    fn browsing() -> Ctx {
        Ctx { editable: true, tabs: true, can_keep: true, ..Default::default() }
    }

    #[test]
    fn tabs_keys() {
        let c = browsing();
        assert_eq!(action(Key::Char('t'), CTRL, c), Some(NewTab));
        assert_eq!(action(Key::Char('w'), CTRL, c), Some(CloseTab));
        assert_eq!(action(Key::Tab, CTRL, c), Some(NextTab));
        assert_eq!(action(Key::Tab, CTRL_SHIFT, c), Some(PrevTab));
        assert_eq!(action(Key::PageDown, CTRL, c), Some(NextTab));
        assert_eq!(action(Key::PageUp, CTRL, c), Some(PrevTab));
        for n in 1..=9 {
            assert_eq!(action(Key::Digit(n), CTRL, c), Some(Tab(n)));
        }
        assert_eq!(action(Key::Digit(0), CTRL, c), None);
        // (a plain Tab or digit is the page's)
        assert_eq!(action(Key::Tab, NONE, c), None);
        assert_eq!(action(Key::Digit(1), NONE, c), None);
    }

    #[test]
    fn one_page_modes_have_no_tabs() {
        // (--lens, --portal, --signin, --quicklook)
        let lens = Ctx { editable: true, ..Default::default() };
        let quicklook = Ctx { quicklook: true, ..Default::default() };
        for c in [lens, quicklook, Ctx::default()] {
            assert_eq!(action(Key::Char('t'), CTRL, c), None);
            assert_eq!(action(Key::Tab, CTRL, c), None);
            assert_eq!(action(Key::Digit(2), CTRL, c), None);
            assert_eq!(action(Key::Char('k'), CTRL, c), None);
            // (Ctrl+W closes the window)
            assert_eq!(action(Key::Char('w'), CTRL, c), Some(Close));
        }
        assert_eq!(action(Key::Space, NONE, quicklook), Some(Close));
        assert_eq!(action(Key::Space, NONE, browsing()), None);
        assert_eq!(action(Key::Char('l'), CTRL, quicklook), None);
    }

    #[test]
    fn esc_and_keeping() {
        let c = browsing();
        assert_eq!(action(Key::Escape, NONE, c), Some(Close));
        assert_eq!(action(Key::Char('k'), CTRL, c), Some(ToggleKeep));
        // (kept: Esc never closes it)
        let kept = Ctx { kept: true, ..c };
        assert_eq!(action(Key::Escape, NONE, kept), None);
        assert_eq!(action(Key::Char('k'), CTRL, kept), Some(ToggleKeep));
        // (full screen, or the field being edited: Esc leaves that, never closes)
        assert_eq!(action(Key::Escape, NONE, Ctx { fullscreen: true, ..c }), None);
        assert_eq!(action(Key::Escape, NONE, Ctx { editing: true, ..c }), None);
        // (Ctrl+W still closes a kept window's tab)
        assert_eq!(action(Key::Char('w'), CTRL, kept), Some(CloseTab));
    }

    #[test]
    fn the_rest_as_before() {
        let c = browsing();
        assert_eq!(action(Key::Char('l'), CTRL, c), Some(Edit));
        assert_eq!(action(Key::F6, NONE, c), Some(Edit));
        assert_eq!(action(Key::Char('d'), ALT, c), Some(Edit));
        assert_eq!(action(Key::Left, ALT, c), Some(Back));
        assert_eq!(action(Key::Right, ALT, c), Some(Forward));
        assert_eq!(action(Key::F5, NONE, c), Some(Reload));
        assert_eq!(action(Key::Char('r'), CTRL, c), Some(Reload));
        // (Ctrl+R while typing an address is the field's)
        assert_eq!(action(Key::Char('r'), CTRL, Ctx { editing: true, ..c }), None);
        assert_eq!(action(Key::Left, NONE, c), None);
        assert_eq!(action(Key::Other, CTRL, c), None);
    }
}
