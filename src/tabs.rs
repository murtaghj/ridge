//! An ordered list of tabs with one active, following Chrome's rules.
//! Generic so the rules are tested without real terminals.

pub struct Tabs<T> {
    items: Vec<T>,
    active: usize,
}

impl<T> Tabs<T> {
    pub fn new(first: T) -> Tabs<T> {
        Tabs { items: vec![first], active: 0 }
    }
    pub fn len(&self) -> usize {
        self.items.len()
    }

    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    pub fn active(&self) -> usize {
        self.active
    }

    pub fn get(&self, i: usize) -> Option<&T> {
        self.items.get(i)
    }

    pub fn get_mut(&mut self, i: usize) -> Option<&mut T> {
        self.items.get_mut(i)
    }

    /// Panics if empty: a window with no tabs is closed, never drawn.
    pub fn active_item(&self) -> &T {
        &self.items[self.active]
    }

    pub fn active_item_mut(&mut self) -> &mut T {
        &mut self.items[self.active]
    }

    pub fn iter(&self) -> std::slice::Iter<'_, T> {
        self.items.iter()
    }

    pub fn iter_mut(&mut self) -> std::slice::IterMut<'_, T> {
        self.items.iter_mut()
    }

    /// A new tab opens right after the active one and becomes active.
    pub fn insert_after_active(&mut self, t: T) -> usize {
        let i = if self.items.is_empty() { 0 } else { self.active + 1 };
        self.insert(i, t);
        i
    }

    /// Insert at `i` (clamped to the end) and make it active.
    pub fn insert(&mut self, i: usize, t: T) {
        let i = i.min(self.items.len());
        self.items.insert(i, t);
        self.active = i;
    }

    /// Closing the active tab activates its right neighbour, or its left
    /// one if it was last; closing another tab leaves the same tab active.
    pub fn remove(&mut self, i: usize) -> Option<T> {
        if i >= self.items.len() {
            return None;
        }
        let item = self.items.remove(i);
        if i < self.active || (i == self.active && self.active == self.items.len()) {
            self.active = self.active.saturating_sub(1);
        }
        Some(item)
    }

    pub fn select(&mut self, i: usize) {
        if i < self.items.len() {
            self.active = i;
        }
    }

    pub fn select_last(&mut self) {
        self.active = self.items.len().saturating_sub(1);
    }

    pub fn next(&mut self) {
        if !self.items.is_empty() {
            self.active = (self.active + 1) % self.items.len();
        }
    }

    pub fn prev(&mut self) {
        if !self.items.is_empty() {
            self.active = (self.active + self.items.len() - 1) % self.items.len();
        }
    }

    /// Move a tab; whichever tab was active stays active.
    pub fn move_tab(&mut self, from: usize, to: usize) {
        if from >= self.items.len() {
            return;
        }
        let to = to.min(self.items.len() - 1);
        let item = self.items.remove(from);
        self.items.insert(to, item);
        self.active = if self.active == from {
            to
        } else if from < self.active && to >= self.active {
            self.active - 1
        } else if from > self.active && to <= self.active {
            self.active + 1
        } else {
            self.active
        };
    }

    pub fn position(&self, pred: impl Fn(&T) -> bool) -> Option<usize> {
        self.items.iter().position(pred)
    }
}

/// The tabs closed lately, newest last: where each was and what to bring
/// back (`T`: for a terminal, its folder).
pub struct Closed<T> {
    list: Vec<(usize, T)>,
}

impl<T> Default for Closed<T> {
    fn default() -> Closed<T> {
        Closed { list: Vec::new() }
    }
}

impl<T> Closed<T> {
    /// How many closed tabs are remembered.
    pub const KEEP: usize = 10;

    /// Remember the tab that was at `index`.
    pub fn push(&mut self, index: usize, what: T) {
        self.list.push((index, what));
        if self.list.len() > Self::KEEP {
            self.list.remove(0);
        }
    }

    /// The last closed tab, and where to put it among `len` tabs.
    pub fn pop(&mut self, len: usize) -> Option<(usize, T)> {
        self.list.pop().map(|(index, what)| (index.min(len), what))
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn closed_tabs_come_back_newest_first_where_they_were() {
        let mut closed = Closed::default();
        assert_eq!(closed.pop(3), None::<(usize, &str)>);
        closed.push(1, "a");
        closed.push(4, "b");
        // Only two tabs are left: "b" goes at the end.
        assert_eq!(closed.pop(2), Some((2, "b")));
        assert_eq!(closed.pop(3), Some((1, "a")));
        assert_eq!(closed.pop(4), None);
    }

    #[test]
    fn only_the_last_ten_closed_tabs_are_kept() {
        let mut closed = Closed::default();
        for i in 0..15 {
            closed.push(0, i);
        }
        let mut back = Vec::new();
        while let Some((_, what)) = closed.pop(1) {
            back.push(what);
        }
        assert_eq!(back, (5..15).rev().collect::<Vec<_>>());
    }

    use super::*;

    fn tabs(items: &[&'static str], active: usize) -> Tabs<&'static str> {
        let mut t = Tabs::new(items[0]);
        for (i, item) in items.iter().enumerate().skip(1) {
            t.insert(i, item);
        }
        t.select(active);
        t
    }

    fn state(t: &Tabs<&'static str>) -> (Vec<&'static str>, usize) {
        (t.iter().copied().collect(), t.active())
    }

    #[test]
    fn new_tab_opens_after_active_and_becomes_active() {
        let mut t = tabs(&["a", "b"], 0);
        assert_eq!(t.insert_after_active("c"), 1);
        assert_eq!(state(&t), (vec!["a", "c", "b"], 1));
    }

    #[test]
    fn closing_active_activates_right_neighbour() {
        let mut t = tabs(&["a", "b", "c"], 1);
        assert_eq!(t.remove(1), Some("b"));
        assert_eq!(state(&t), (vec!["a", "c"], 1));
    }

    #[test]
    fn closing_last_active_activates_left() {
        let mut t = tabs(&["a", "b"], 1);
        t.remove(1);
        assert_eq!(state(&t), (vec!["a"], 0));
    }

    #[test]
    fn closing_inactive_tab_keeps_active() {
        let mut t = tabs(&["a", "b", "c"], 2);
        t.remove(0);
        assert_eq!(state(&t), (vec!["b", "c"], 1));
        assert_eq!(*t.active_item(), "c");
    }

    #[test]
    fn removing_out_of_range_is_none() {
        let mut t = tabs(&["a"], 0);
        assert_eq!(t.remove(3), None);
        assert_eq!(t.len(), 1);
    }

    #[test]
    fn removing_the_only_tab_leaves_empty() {
        let mut t = tabs(&["a"], 0);
        assert_eq!(t.remove(0), Some("a"));
        assert!(t.is_empty());
    }

    #[test]
    fn next_and_prev_wrap() {
        let mut t = tabs(&["a", "b", "c"], 2);
        t.next();
        assert_eq!(t.active(), 0);
        t.prev();
        assert_eq!(t.active(), 2);
    }

    #[test]
    fn select_out_of_range_is_ignored() {
        let mut t = tabs(&["a", "b"], 1);
        t.select(5);
        assert_eq!(t.active(), 1);
        t.select_last();
        assert_eq!(t.active(), 1);
        t.select(0);
        t.select_last();
        assert_eq!(t.active(), 1);
    }

    #[test]
    fn move_tab_keeps_active_item_active() {
        let mut t = tabs(&["a", "b", "c"], 0);
        t.move_tab(0, 2);
        assert_eq!(state(&t), (vec!["b", "c", "a"], 2));
    }

    #[test]
    fn move_inactive_across_active() {
        let mut t = tabs(&["a", "b", "c"], 1);
        t.move_tab(2, 0);
        assert_eq!(state(&t), (vec!["c", "a", "b"], 2));
    }

    #[test]
    fn insert_clamps_and_activates() {
        let mut t = tabs(&["a", "b"], 0);
        t.insert(9, "z");
        assert_eq!(state(&t), (vec!["a", "b", "z"], 2));
    }

    #[test]
    fn position_finds_an_item() {
        let t = tabs(&["a", "b", "c"], 0);
        assert_eq!(t.position(|x| *x == "c"), Some(2));
        assert_eq!(t.position(|x| *x == "q"), None);
    }
}
