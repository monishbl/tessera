//! Lists that change in place.
//!
//! A Slint `for` over a model makes one element per row and keeps it while
//! the model keeps the row. Handing a component a new model
//! (`set_x(ModelRc::new(VecModel::from(v)))`) drops every element and makes
//! them all again: pictures load again, animations start over, hovers and
//! presses are lost, and the whole list is drawn anew. The QML's Repeaters
//! over a ScriptModel keep their delegates. So a list a part refreshes is one
//! `Rows`, handed to the component once; each refresh only changes the rows
//! that differ, adds the new ones at the end and removes the extra ones.
//!
//!   let rows = Rows::new();              // kept in the part, beside its window
//!   ui.set_items(rows.model());          // once, when the window is made
//!   rows.set(new_items);                 // every refresh after
//!
//! `set_keyed` matches rows by a key instead of by position (a list whose
//! rows move: notifications arriving at the top, windows reordering), so a
//! row that only moved is moved, not rebuilt.

use slint::{Model, ModelRc, VecModel};
use std::rc::Rc;

pub struct Rows<T: Clone + PartialEq + 'static> {
    model: Rc<VecModel<T>>,
}

impl<T: Clone + PartialEq + 'static> Default for Rows<T> {
    fn default() -> Self {
        Self::new()
    }
}

impl<T: Clone + PartialEq + 'static> Clone for Rows<T> {
    fn clone(&self) -> Self {
        Self { model: self.model.clone() }
    }
}

impl<T: Clone + PartialEq + 'static> Rows<T> {
    pub fn new() -> Self {
        Self { model: Rc::new(VecModel::default()) }
    }

    /// The model to hand the component (once)
    pub fn model(&self) -> ModelRc<T> {
        ModelRc::from(self.model.clone())
    }

    pub fn len(&self) -> usize {
        self.model.row_count()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub fn get(&self, i: usize) -> Option<T> {
        self.model.row_data(i)
    }

    /// The rows now, by position: only those that differ change
    pub fn set(&self, new: Vec<T>) -> bool {
        let m = &self.model;
        let mut changed = false;
        let old = m.row_count();
        for (i, v) in new.iter().enumerate() {
            if i < old {
                if m.row_data(i).as_ref() != Some(v) {
                    m.set_row_data(i, v.clone());
                    changed = true;
                }
            } else {
                m.push(v.clone());
                changed = true;
            }
        }
        while m.row_count() > new.len() {
            m.remove(m.row_count() - 1);
            changed = true;
        }
        changed
    }

    /// The rows now, matched by `key`: a row whose key is still there keeps its
    /// element (moved if it moved, its data updated if it changed); rows whose
    /// key went are removed, new keys inserted where they belong
    pub fn set_keyed<K: PartialEq>(&self, new: Vec<T>, key: impl Fn(&T) -> K) -> bool {
        let m = &self.model;
        let old: Vec<K> = m.iter().map(|v| key(&v)).collect();
        // each new row's old one (the same key twice: the first not taken yet)
        let mut taken = vec![false; old.len()];
        let from: Vec<Option<usize>> = new
            .iter()
            .map(|v| {
                let k = key(v);
                let at = (0..old.len()).find(|&j| !taken[j] && old[j] == k)?;
                taken[at] = true;
                Some(at)
            })
            .collect();
        // those that keep their element; one that moved past them is taken
        // out and put back (Slint has no move)
        let stays = staying(&from);
        let mut keep = vec![false; old.len()];
        for (f, _) in from.iter().zip(&stays).filter(|(_, s)| **s) {
            keep[f.unwrap()] = true;
        }
        let mut changed = false;
        for j in (0..old.len()).rev().filter(|&j| !keep[j]) {
            m.remove(j);
            changed = true;
        }
        for (want, (v, stays)) in new.into_iter().zip(stays).enumerate() {
            if !stays {
                m.insert(want, v);
                changed = true;
            } else if m.row_data(want).as_ref() != Some(&v) {
                m.set_row_data(want, v);
                changed = true;
            }
        }
        changed
    }
}

/// Which rows stay where they are when a list takes a new order (`from`: each
/// new row's old place, None for a new one): as many as can, so the one row
/// that moved down is the one made again, not every row it passed. (Of
/// equally many, those further down.)
fn staying(from: &[Option<usize>]) -> Vec<bool> {
    // the longest run of old places going up, ending at each row
    let mut best: Vec<(usize, Option<usize>)> = Vec::with_capacity(from.len());
    for (i, f) in from.iter().enumerate() {
        let Some(f) = f else {
            best.push((0, None));
            continue;
        };
        let before = (0..i).filter(|&j| from[j].is_some_and(|p| p < *f)).max_by_key(|&j| (best[j].0, j));
        best.push((before.map_or(0, |j| best[j].0) + 1, before));
    }
    let mut stays = vec![false; from.len()];
    let mut at = (0..from.len()).filter(|&i| from[i].is_some()).max_by_key(|&i| (best[i].0, i));
    while let Some(i) = at {
        stays[i] = true;
        at = best[i].1;
    }
    stays
}

/// A list inside a row (a card's buttons, a block's options): the same model
/// for the same contents. Slint compares models by identity, so a row
/// holding a model made afresh never equals its old self: `Rows::set`
/// changed every such row on every refresh and its inner list was made
/// again (a hovered button lost its hover). Equal contents get the model
/// made for them before (the last 256 kept per type; never changed in place).
pub fn shared<T: Clone + PartialEq + 'static>(v: Vec<T>) -> ModelRc<T> {
    use std::any::{Any, TypeId};
    use std::cell::RefCell;
    use std::collections::HashMap;
    thread_local! {
        static KEPT: RefCell<HashMap<TypeId, Box<dyn Any>>> = RefCell::new(HashMap::new());
    }
    if v.is_empty() {
        return ModelRc::default();
    }
    KEPT.with(|k| {
        let mut k = k.borrow_mut();
        let list = k.entry(TypeId::of::<T>()).or_insert_with(|| Box::new(Vec::<(Vec<T>, ModelRc<T>)>::new()));
        let list = list.downcast_mut::<Vec<(Vec<T>, ModelRc<T>)>>().unwrap();
        if let Some(i) = list.iter().position(|(c, _)| *c == v) {
            // (most recently used at the end)
            let e = list.remove(i);
            let m = e.1.clone();
            list.push(e);
            return m;
        }
        let m = ModelRc::new(VecModel::from(v.clone()));
        list.push((v, m.clone()));
        if list.len() > 256 {
            list.remove(0);
        }
        m
    })
}

impl<T: Clone + PartialEq + 'static> Rows<T> {
    /// `set_keyed`, with one row that must keep its element whatever moves
    /// (`held`: a password is being typed in it). A row that moves is taken
    /// out and put back, which makes it again: here the rows on the wrong
    /// side of the held one go first, so it's never the one that moves
    pub fn set_keyed_holding<K: PartialEq>(&self, new: Vec<T>, key: impl Fn(&T) -> K, held: &K) -> bool {
        let m = &self.model;
        let mut changed = false;
        let at = m.iter().position(|v| key(&v) == *held);
        if let (Some(at), Some(to)) = (at, new.iter().position(|v| key(v) == *held)) {
            for i in (0..m.row_count()).rev().filter(|i| *i != at) {
                let k = key(&m.row_data(i).unwrap());
                let side = if i < at { &new[..to] } else { &new[to + 1..] };
                if !side.iter().any(|v| key(v) == k) {
                    m.remove(i);
                    changed = true;
                }
            }
        }
        self.set_keyed(new, key) || changed
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn equal_contents_share_one_model() {
        let a = super::shared(vec![1, 2, 3]);
        let b = super::shared(vec![1, 2, 3]);
        let c = super::shared(vec![1, 2]);
        assert!(a == b && a != c);
        assert!(super::shared::<i32>(vec![]) == super::shared::<i32>(vec![]));
    }
    use super::*;

    fn all(r: &Rows<(u32, &'static str)>) -> Vec<(u32, &'static str)> {
        (0..r.len()).map(|i| r.get(i).unwrap()).collect()
    }

    #[test]
    fn by_position_changes_only_what_differs() {
        let r = Rows::new();
        assert!(r.set(vec![(1, "a"), (2, "b")]));
        assert!(!r.set(vec![(1, "a"), (2, "b")]));
        assert!(r.set(vec![(1, "a"), (2, "B"), (3, "c")]));
        assert_eq!(all(&r), vec![(1, "a"), (2, "B"), (3, "c")]);
        assert!(r.set(vec![(1, "a")]));
        assert_eq!(all(&r), vec![(1, "a")]);
    }

    #[test]
    fn only_the_row_that_moved_is_made_again() {
        let f = |v: &[i32]| staying(&v.iter().map(|&i| usize::try_from(i).ok()).collect::<Vec<_>>());
        // the first to the end: the others stay (they were all made again)
        assert_eq!(f(&[1, 2, 0]), [true, true, false]);
        // the last to the top
        assert_eq!(f(&[2, 0, 1]), [false, true, true]);
        // two that swap: the one now below stays
        assert_eq!(f(&[1, 0]), [false, true]);
        // a new one among them
        assert_eq!(f(&[0, -1, 1]), [true, false, true]);
        assert!(f(&[]).is_empty());
    }

    #[test]
    fn every_order_comes_out_as_asked() {
        // all lists of up to four rows out of three keys (some twice, some gone)
        let mut lists: Vec<Vec<(u32, &'static str)>> = vec![vec![]];
        let mut last = lists.clone();
        for _ in 0..4 {
            last = last.iter().flat_map(|l| (0..3).map(move |k| [l.clone(), vec![(k, "a")]].concat())).collect();
            lists.extend(last.clone());
        }
        for a in &lists {
            for b in &lists {
                let r = Rows::new();
                r.set(a.clone());
                let b: Vec<_> = b.iter().map(|x| (x.0, "b")).collect();
                r.set_keyed(b.clone(), |v| v.0);
                assert_eq!(all(&r), b, "from {a:?}");
                assert!(!r.set_keyed(b, |v| v.0));
            }
        }
    }

    #[test]
    fn by_key_keeps_moves_and_updates() {
        let r = Rows::new();
        let k = |v: &(u32, &'static str)| v.0;
        r.set_keyed(vec![(1, "a"), (2, "b"), (3, "c")], k);
        // a new one on top, one gone, one changed
        assert!(r.set_keyed(vec![(4, "d"), (1, "a"), (3, "C")], k));
        assert_eq!(all(&r), vec![(4, "d"), (1, "a"), (3, "C")]);
        // reordered
        r.set_keyed(vec![(3, "C"), (4, "d"), (1, "a")], k);
        assert_eq!(all(&r), vec![(3, "C"), (4, "d"), (1, "a")]);
        assert!(!r.set_keyed(vec![(3, "C"), (4, "d"), (1, "a")], k));
    }

    #[test]
    fn the_held_row_keeps_its_element_when_it_moves() {
        // (a `for` keeps an element while its row is neither removed nor inserted)
        struct Seen(std::cell::RefCell<Vec<u32>>, std::cell::Cell<bool>);
        impl i_slint_core::model::ModelChangeListener for Seen {
            fn row_changed(self: std::pin::Pin<&Self>, _: usize) {}
            fn row_added(self: std::pin::Pin<&Self>, i: usize, n: usize) {
                for k in 0..n {
                    self.0.borrow_mut().insert(i + k, 0);
                }
            }
            fn row_removed(self: std::pin::Pin<&Self>, i: usize, n: usize) {
                if self.0.borrow_mut().drain(i..i + n).any(|x| x == 7) {
                    self.1.set(true);
                }
            }
            fn reset(self: std::pin::Pin<&Self>) {
                self.1.set(true);
            }
        }
        let r = Rows::new();
        let k = |v: &(u32, &'static str)| v.0;
        r.set_keyed(vec![(1, "a"), (2, "b"), (3, "c"), (4, "d")], k);
        let seen = Box::pin(i_slint_core::model::ModelChangeListenerContainer::new(Seen(std::cell::RefCell::new(vec![0, 0, 7, 0]), std::cell::Cell::new(false))));
        r.model.model_tracker().attach_peer(seen.as_ref().model_peer());
        // 3 rises to the top, 5 is new, 2 went
        r.set_keyed_holding(vec![(5, "e"), (3, "c"), (4, "d"), (1, "a")], k, &3);
        assert_eq!(all(&r), vec![(5, "e"), (3, "c"), (4, "d"), (1, "a")]);
        assert!(!seen.1.get());
        assert_eq!(*seen.0.borrow(), vec![0, 7, 0, 0]);
        // and falls to the end, past all the others
        r.set_keyed_holding(vec![(5, "e"), (4, "d"), (1, "a"), (3, "c")], k, &3);
        assert_eq!(all(&r), vec![(5, "e"), (4, "d"), (1, "a"), (3, "c")]);
        assert!(!seen.1.get());
    }
}
