//! Terminals side by side: which tabs are shown, from left to right. The tab the keyboard
//! goes to is always one of them. UI-free so it can be tested.

/// More would leave no room for text.
pub const MAX: usize = 6;

/// The tabs of the split from left to right; empty while one terminal fills the pane.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct Panes(Vec<u64>);

impl Panes {
    /// What is on screen while `active` has the keyboard.
    pub fn shown(&self, active: u64) -> Vec<u64> {
        if self.0.contains(&active) {
            self.0.clone()
        } else {
            vec![active]
        }
    }

    pub fn is_split(&self) -> bool {
        !self.0.is_empty()
    }

    /// Whether `id` can be put beside another one: a shown one only moves.
    pub fn has_room(&self, id: Option<u64>) -> bool {
        self.0.len() < MAX || id.is_some_and(|id| self.0.contains(&id))
    }

    /// Shows `id` on one side of `beside`.
    pub fn put(&mut self, id: u64, beside: u64, left: bool) {
        if id == beside || !self.has_room(Some(id)) {
            return;
        }
        if !self.0.contains(&beside) {
            self.0 = vec![beside];
        }
        self.0.retain(|p| *p != id);
        let at = self.0.iter().position(|p| *p == beside).unwrap_or(0);
        self.0.insert(if left { at } else { at + 1 }, id);
    }

    /// The keyboard went from `from` to `to`: a tab that was not on screen takes its place.
    pub fn activated(&mut self, from: u64, to: u64) {
        if !self.0.contains(&to) {
            if let Some(p) = self.0.iter_mut().find(|p| **p == from) {
                *p = to;
            }
        }
    }

    /// Tab `id` is gone. Returns the pane next to it, for the keyboard to go to.
    pub fn closed(&mut self, id: u64) -> Option<u64> {
        let at = self.0.iter().position(|p| *p == id)?;
        self.0.remove(at);
        let next = self.0.get(at.saturating_sub(1)).copied();
        if self.0.len() < 2 {
            self.0.clear();
        }
        next
    }

    /// Back to one terminal on screen; the others stay as tabs.
    pub fn end(&mut self) {
        self.0.clear();
    }
}

/// The pane out of `n` equally wide ones that a pointer at `x` is over, and whether it is in
/// that pane's left half. The area starts at `left` and is `width` wide.
pub fn drop_spot(x: f32, left: f32, width: f32, n: usize) -> (usize, bool) {
    let n = n.max(1);
    let halves = ((x - left) / width.max(1.) * (2 * n) as f32).max(0.) as usize;
    let half = halves.min(2 * n - 1);
    (half / 2, half.is_multiple_of(2))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_beside_the_one_that_is_meant() {
        let mut p = Panes::default();
        assert_eq!(p.shown(1), [1]);
        p.put(2, 1, false);
        p.put(3, 1, false);
        p.put(4, 1, true);
        assert_eq!(p.shown(3), [4, 1, 3, 2]);
        // One that is on screen moves.
        p.put(2, 4, true);
        assert_eq!(p.shown(3), [2, 4, 1, 3]);
        p.put(2, 2, true);
        assert_eq!(p.shown(3), [2, 4, 1, 3]);
    }

    #[test]
    fn another_tab_takes_the_place_of_the_active_one() {
        let mut p = Panes::default();
        p.activated(1, 2);
        assert!(!p.is_split());
        p.put(2, 1, false);
        p.activated(2, 1);
        assert_eq!(p.shown(1), [1, 2]);
        p.activated(1, 9);
        assert_eq!(p.shown(9), [9, 2]);
    }

    #[test]
    fn closing_goes_to_the_neighbour_and_ends_a_split_of_two() {
        let mut p = Panes::default();
        p.put(2, 1, false);
        p.put(3, 2, false);
        assert_eq!(p.closed(7), None);
        assert_eq!(p.closed(2), Some(1));
        assert_eq!(p.closed(1), Some(3));
        assert!(!p.is_split());
        assert_eq!(p.closed(3), None);
    }

    #[test]
    fn there_is_a_limit() {
        let mut p = Panes::default();
        for id in 2..20 {
            p.put(id, 1, false);
        }
        assert_eq!(p.shown(1).len(), MAX);
        assert!(!p.has_room(None) && !p.has_room(Some(19)) && p.has_room(Some(2)));
    }

    #[test]
    fn a_drop_lands_on_the_half_under_the_pointer() {
        assert_eq!(drop_spot(110., 100., 400., 1), (0, true));
        assert_eq!(drop_spot(300., 100., 400., 1), (0, false));
        assert_eq!(drop_spot(390., 100., 400., 2), (1, true));
        assert_eq!(drop_spot(900., 100., 400., 2), (1, false));
        assert_eq!(drop_spot(0., 100., 0., 2), (0, true));
    }
}
