//! The tabs of a browsing window: their order, which one is shown, where a
//! new one goes and which one shows when one closes. Only plain browsing has
//! tabs (--lens, --portal, --signin, --quicklook and --render are one page
//! each), and only a few: it's a quick-look browser, not a main one. The
//! widgets are main.rs's; this is the bookkeeping, by tab id.

#[derive(Clone, Debug, PartialEq)]
pub struct Tabs {
    order: Vec<u64>,
    current: Option<u64>,
    /// (tab, the tab whose link opened it): a link's background tabs line
    /// up after it, in the order they were opened
    openers: Vec<(u64, u64)>,
    next: u64,
}

impl Default for Tabs {
    fn default() -> Self {
        Tabs { order: Vec::new(), current: None, openers: Vec::new(), next: 1 }
    }
}

impl Tabs {
    pub fn len(&self) -> usize {
        self.order.len()
    }

    #[allow(dead_code)] // (the tests', and len's pair)
    pub fn is_empty(&self) -> bool {
        self.order.is_empty()
    }

    /// The tabs left to right
    pub fn order(&self) -> &[u64] {
        &self.order
    }

    /// The tab shown
    pub fn current(&self) -> Option<u64> {
        self.current
    }

    pub fn index_of(&self, id: u64) -> Option<usize> {
        self.order.iter().position(|&t| t == id)
    }

    fn opener_of(&self, id: u64) -> Option<u64> {
        self.openers.iter().find(|(t, _)| *t == id).map(|(_, o)| *o)
    }

    /// A new tab. Opened from a link (`opener`): after that tab and the tabs
    /// its links opened before; else (Ctrl+T, a link from the shell, a
    /// window.open) at the end. Shown when `select`, or when it's the first.
    pub fn open(&mut self, opener: Option<u64>, select: bool) -> u64 {
        let id = self.next;
        self.next += 1;
        let opener = opener.filter(|o| self.index_of(*o).is_some());
        let at = match opener.and_then(|o| self.index_of(o)) {
            Some(i) => {
                let mut j = i + 1;
                while j < self.order.len() && self.opener_of(self.order[j]) == opener {
                    j += 1;
                }
                j
            }
            None => self.order.len(),
        };
        self.order.insert(at, id);
        if let Some(o) = opener {
            self.openers.push((id, o));
        }
        if select || self.current.is_none() {
            self.select(id);
        }
        id
    }

    /// Closes a tab. When it was the one shown, its right-hand neighbour
    /// shows (the left-hand one for the last tab). The tab shown after.
    pub fn close(&mut self, id: u64) -> Option<u64> {
        let Some(i) = self.index_of(id) else { return self.current };
        self.order.remove(i);
        self.openers.retain(|(t, o)| *t != id && *o != id);
        if self.current == Some(id) {
            self.current = if self.order.is_empty() { None } else { Some(self.order[i.min(self.order.len() - 1)]) };
        }
        self.current
    }

    /// Shows this tab (choosing another one forgets which links opened which:
    /// the next link's tab goes right after the tab it's on)
    pub fn select(&mut self, id: u64) -> bool {
        if self.index_of(id).is_none() {
            return false;
        }
        if self.current != Some(id) {
            self.openers.clear();
        }
        self.current = Some(id);
        true
    }

    /// The next (`by` 1) or the one before (-1), round the ends
    pub fn step(&mut self, by: i32) -> Option<u64> {
        let n = self.order.len() as i32;
        if n == 0 {
            return None;
        }
        let i = self.current.and_then(|c| self.index_of(c)).unwrap_or(0) as i32;
        let id = self.order[(i + by).rem_euclid(n) as usize];
        self.select(id);
        Some(id)
    }

    /// Ctrl+1…Ctrl+8: that tab (when there are that many); Ctrl+9: the last
    pub fn number(&mut self, n: u8) -> Option<u64> {
        let i = match n {
            1..=8 => n as usize - 1,
            9 => self.order.len().checked_sub(1)?,
            _ => return None,
        };
        let id = *self.order.get(i)?;
        self.select(id);
        Some(id)
    }

    /// A tab dragged to `index` (as counted once it's out of the row)
    pub fn move_to(&mut self, id: u64, index: usize) -> bool {
        let Some(i) = self.index_of(id) else { return false };
        let to = index.min(self.order.len() - 1);
        if to == i {
            return false;
        }
        self.order.remove(i);
        self.order.insert(to, id);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn opening_and_selecting() {
        let mut t = Tabs::default();
        let a = t.open(None, false);
        // (the first is shown, selected or not)
        assert_eq!(t.current(), Some(a));
        let b = t.open(None, true);
        let c = t.open(None, false);
        assert_eq!(t.order(), &[a, b, c]);
        assert_eq!(t.current(), Some(b));
        assert!(t.select(c) && t.current() == Some(c));
        assert!(!t.select(99));
        assert_eq!(t.len(), 3);
    }

    #[test]
    fn a_links_tabs_line_up_after_it() {
        let mut t = Tabs::default();
        let a = t.open(None, true);
        let z = t.open(None, false);
        t.select(a);
        let b = t.open(Some(a), false);
        let c = t.open(Some(a), false);
        // (a's links: after a, in the order opened; z stays at the end)
        assert_eq!(t.order(), &[a, b, c, z]);
        assert_eq!(t.current(), Some(a));
        // (a tab chosen: the next link's tab goes right after the one it's on)
        t.select(z);
        t.select(a);
        let d = t.open(Some(a), false);
        assert_eq!(t.order(), &[a, d, b, c, z]);
        // (Ctrl+T: at the end)
        let e = t.open(None, true);
        assert_eq!(*t.order().last().unwrap(), e);
        assert_eq!(t.current(), Some(e));
        // (an opener that's gone: at the end)
        let mut u = Tabs::default();
        let x = u.open(None, true);
        let y = u.open(Some(77), false);
        assert_eq!(u.order(), &[x, y]);
    }

    #[test]
    fn closing() {
        let mut t = Tabs::default();
        let a = t.open(None, true);
        let b = t.open(None, false);
        let c = t.open(None, false);
        t.select(b);
        // (the one shown closed: its right-hand neighbour)
        assert_eq!(t.close(b), Some(c));
        assert_eq!(t.order(), &[a, c]);
        // (the last one closed: the left-hand one)
        assert_eq!(t.close(c), Some(a));
        // (another closed: the shown one stays)
        let d = t.open(None, false);
        assert_eq!(t.close(d), Some(a));
        assert_eq!(t.close(99), Some(a));
        assert_eq!(t.close(a), None);
        assert!(t.is_empty());
        // (ids are never used again)
        assert!(t.open(None, false) > d);
    }

    #[test]
    fn switching_and_numbers() {
        let mut t = Tabs::default();
        let ids: Vec<u64> = (0..4).map(|_| t.open(None, false)).collect();
        assert_eq!(t.current(), Some(ids[0]));
        assert_eq!(t.step(1), Some(ids[1]));
        assert_eq!(t.step(-1), Some(ids[0]));
        // (round the ends)
        assert_eq!(t.step(-1), Some(ids[3]));
        assert_eq!(t.step(1), Some(ids[0]));
        assert_eq!(t.number(2), Some(ids[1]));
        assert_eq!(t.number(9), Some(ids[3]));
        assert_eq!(t.number(5), None);
        assert_eq!(t.current(), Some(ids[3]));
        assert_eq!(t.number(0), None);
        assert_eq!(Tabs::default().step(1), None);
        assert_eq!(Tabs::default().number(9), None);
    }

    #[test]
    fn reordering() {
        let mut t = Tabs::default();
        let a = t.open(None, true);
        let b = t.open(None, false);
        let c = t.open(None, false);
        assert!(t.move_to(a, 2));
        assert_eq!(t.order(), &[b, c, a]);
        assert!(t.move_to(a, 0));
        assert_eq!(t.order(), &[a, b, c]);
        // (past the end: the end)
        assert!(t.move_to(b, 10));
        assert_eq!(t.order(), &[a, c, b]);
        assert!(!t.move_to(b, 2));
        assert!(!t.move_to(99, 0));
        // (the one shown stays shown)
        assert_eq!(t.current(), Some(a));
    }
}
