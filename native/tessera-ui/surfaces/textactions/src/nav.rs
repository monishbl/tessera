//! The keys: the popover is keyboard first. In the list the arrows move,
//! Enter (or Right on Rewrite) acts, Left goes back out of Rewrite's list
//! and Esc goes back, then closes. In the ask and the result, Left/Right
//! and Tab move between the buttons, Enter presses one, Space turns
//! "Don't ask again" on or off, Esc goes back to the list.

/// A key, as the popover reads it
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Key {
    Up,
    Down,
    Left,
    Right,
    Home,
    End,
    Enter,
    Esc,
    Tab,
    BackTab,
    Space,
}

impl Key {
    /// From Slint's key text
    pub fn of(text: &str) -> Option<Key> {
        use slint::platform::Key as K;
        let is = |k: K| text == slint::SharedString::from(k).as_str();
        Some(if is(K::UpArrow) {
            Key::Up
        } else if is(K::DownArrow) {
            Key::Down
        } else if is(K::LeftArrow) {
            Key::Left
        } else if is(K::RightArrow) {
            Key::Right
        } else if is(K::Home) {
            Key::Home
        } else if is(K::End) {
            Key::End
        } else if is(K::Return) || text == "\n" {
            Key::Enter
        } else if is(K::Escape) {
            Key::Esc
        } else if is(K::Tab) {
            Key::Tab
        } else if is(K::Backtab) {
            Key::BackTab
        } else if text == " " {
            Key::Space
        } else {
            return None;
        })
    }
}

/// Which screen the popover shows
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Screen {
    #[default]
    List,
    /// "Send to <model>?": Send, Not now
    Ask,
    /// an answer (or why there isn't one), with its buttons
    Result,
}

/// What a key does
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Do {
    Nothing,
    /// the hot row moved: redraw
    Moved,
    /// act on the list's row
    Activate(usize),
    /// out of Rewrite's list, or back to the list
    Back,
    Close,
    /// press the button
    Press(usize),
    ToggleDontAsk,
}

/// Where the keys are
#[derive(Clone, Debug, Default)]
pub struct Nav {
    pub screen: Screen,
    /// rows in the list, and the lit one
    pub rows: usize,
    pub hot: usize,
    /// in Rewrite's list
    pub sub: bool,
    /// buttons on the ask or result, and the lit one
    pub buttons: usize,
    pub button: usize,
}

impl Nav {
    pub fn key(&mut self, k: Key, shift: bool) -> Do {
        match self.screen {
            Screen::List => self.list(k),
            Screen::Ask | Screen::Result => self.buttons(k, shift),
        }
    }

    fn list(&mut self, k: Key) -> Do {
        let n = self.rows;
        match k {
            _ if n == 0 && k != Key::Esc => Do::Nothing,
            Key::Up | Key::BackTab => {
                self.hot = (self.hot + n - 1) % n;
                Do::Moved
            }
            Key::Down | Key::Tab => {
                self.hot = (self.hot + 1) % n;
                Do::Moved
            }
            Key::Home => {
                self.hot = 0;
                Do::Moved
            }
            Key::End => {
                self.hot = n - 1;
                Do::Moved
            }
            Key::Enter => Do::Activate(self.hot.min(n - 1)),
            // (Right opens Rewrite's list; the caller knows which row that is)
            Key::Right if !self.sub => Do::Activate(self.hot.min(n - 1)),
            Key::Left if self.sub => Do::Back,
            Key::Esc if self.sub => Do::Back,
            Key::Esc => Do::Close,
            _ => Do::Nothing,
        }
    }

    fn buttons(&mut self, k: Key, shift: bool) -> Do {
        let n = self.buttons;
        match k {
            Key::Esc => Do::Back,
            Key::Space if self.screen == Screen::Ask => Do::ToggleDontAsk,
            _ if n == 0 => Do::Nothing,
            Key::Left | Key::BackTab => {
                self.button = (self.button + n - 1) % n;
                Do::Moved
            }
            Key::Tab if shift => {
                self.button = (self.button + n - 1) % n;
                Do::Moved
            }
            Key::Right | Key::Tab => {
                self.button = (self.button + 1) % n;
                Do::Moved
            }
            Key::Enter => Do::Press(self.button.min(n - 1)),
            _ => Do::Nothing,
        }
    }

    /// The list, with these many rows, the first lit
    pub fn show_list(&mut self, rows: usize, sub: bool) {
        self.screen = Screen::List;
        self.rows = rows;
        self.hot = 0;
        self.sub = sub;
    }

    /// The ask or a result, with these many buttons, the first lit
    pub fn show(&mut self, screen: Screen, buttons: usize) {
        self.screen = screen;
        self.buttons = buttons;
        self.button = 0;
    }

    /// The buttons changed (an answer came: Replace may be there now); the
    /// lit one stays where it can
    pub fn set_buttons(&mut self, buttons: usize) {
        self.buttons = buttons;
        self.button = self.button.min(buttons.saturating_sub(1));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_list_wraps_and_acts() {
        let mut n = Nav::default();
        n.show_list(4, false);
        assert_eq!(n.key(Key::Up, false), Do::Moved);
        assert_eq!(n.hot, 3);
        assert_eq!(n.key(Key::Down, false), Do::Moved);
        assert_eq!(n.hot, 0);
        n.key(Key::Down, false);
        assert_eq!(n.key(Key::Enter, false), Do::Activate(1));
        assert_eq!(n.key(Key::Right, false), Do::Activate(1));
        assert_eq!(n.key(Key::End, false), Do::Moved);
        assert_eq!(n.hot, 3);
        assert_eq!(n.key(Key::Left, false), Do::Nothing);
        assert_eq!(n.key(Key::Esc, false), Do::Close);
    }

    #[test]
    fn rewrites_list_goes_back_out() {
        let mut n = Nav::default();
        n.show_list(3, true);
        assert_eq!(n.key(Key::Left, false), Do::Back);
        assert_eq!(n.key(Key::Esc, false), Do::Back);
        assert_eq!(n.key(Key::Right, false), Do::Nothing);
        assert_eq!(n.key(Key::Enter, false), Do::Activate(0));
    }

    #[test]
    fn buttons_on_the_ask_and_the_result() {
        let mut n = Nav::default();
        n.show(Screen::Ask, 2);
        assert_eq!(n.key(Key::Space, false), Do::ToggleDontAsk);
        assert_eq!(n.key(Key::Enter, false), Do::Press(0));
        assert_eq!(n.key(Key::Right, false), Do::Moved);
        assert_eq!(n.key(Key::Enter, false), Do::Press(1));
        assert_eq!(n.key(Key::Tab, false), Do::Moved);
        assert_eq!(n.button, 0);
        assert_eq!(n.key(Key::Tab, true), Do::Moved);
        assert_eq!(n.button, 1);
        assert_eq!(n.key(Key::Esc, false), Do::Back);
        n.show(Screen::Result, 1);
        assert_eq!(n.key(Key::Space, false), Do::Nothing);
        assert_eq!(n.key(Key::Right, false), Do::Moved);
        assert_eq!(n.button, 0);
        n.set_buttons(2);
        n.button = 1;
        n.set_buttons(1);
        assert_eq!(n.button, 0);
        // (busy: no buttons yet, Esc still goes back)
        n.show(Screen::Result, 0);
        assert_eq!(n.key(Key::Enter, false), Do::Nothing);
        assert_eq!(n.key(Key::Esc, false), Do::Back);
    }

    #[test]
    fn an_empty_list_only_closes() {
        let mut n = Nav::default();
        n.show_list(0, false);
        assert_eq!(n.key(Key::Down, false), Do::Nothing);
        assert_eq!(n.key(Key::Enter, false), Do::Nothing);
        assert_eq!(n.key(Key::Esc, false), Do::Close);
    }
}
