//! What a screen reader hears during a rail reorder, after `RailProjects.tsx`'s dnd-kit
//! announcements: the pickup with the group's position, each new landing position once,
//! then the drop or the cancel. Positions are 1-based; a move's position is where the group
//! would land ([`landing_index`] + 1), counted in the list without it.

use crate::rail::drop::landing_index;

/// The announcements of one drag at a time: it remembers the landing position last spoken,
/// so a move that keeps it says nothing (dnd-kit speaks "once per new slot").
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Announcer {
    spoken: Option<usize>,
}

impl Announcer {
    /// `key` was picked up at index `from` of `n` groups.
    pub fn start(&mut self, key: &str, from: usize, n: usize) -> String {
        self.spoken = None;
        format!("Picked up {key}, position {} of {n}.", from + 1)
    }

    /// The drag of `key` (picked up at `from`) now drops into `slot`: its landing position,
    /// or `None` when that position was the last one spoken.
    pub fn moved(&mut self, key: &str, slot: usize, from: usize, n: usize) -> Option<String> {
        let landing = landing_index(slot, from) + 1;
        if self.spoken == Some(landing) {
            return None;
        }
        self.spoken = Some(landing);
        Some(format!("{key} will move to position {landing} of {n}."))
    }

    /// `key` was dropped into `slot`.
    pub fn dropped(&mut self, key: &str, slot: usize, from: usize, n: usize) -> String {
        self.spoken = None;
        let landing = landing_index(slot, from) + 1;
        format!("{key} dropped at position {landing} of {n}.")
    }

    /// The drag of `key` was cancelled.
    pub fn cancelled(&mut self, key: &str) -> String {
        self.spoken = None;
        format!("Reorder cancelled. {key} is back where it was.")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pickup_says_the_group_and_its_position() {
        let mut a = Announcer::default();
        assert_eq!(a.start("proj", 1, 4), "Picked up proj, position 2 of 4.");
    }

    #[test]
    fn a_move_speaks_once_per_new_landing_position() {
        let mut a = Announcer::default();
        a.start("proj", 1, 4);
        // Slots 1 and 2 both leave it where it is (position 2): spoken once.
        assert_eq!(
            a.moved("proj", 1, 1, 4).as_deref(),
            Some("proj will move to position 2 of 4.")
        );
        assert_eq!(a.moved("proj", 2, 1, 4), None);
        assert_eq!(
            a.moved("proj", 4, 1, 4).as_deref(),
            Some("proj will move to position 4 of 4.")
        );
        assert_eq!(a.moved("proj", 4, 1, 4), None);
        assert_eq!(
            a.moved("proj", 0, 1, 4).as_deref(),
            Some("proj will move to position 1 of 4.")
        );
    }

    #[test]
    fn drop_says_where_it_landed() {
        let mut a = Announcer::default();
        a.start("proj", 0, 3);
        assert_eq!(
            a.dropped("proj", 3, 0, 3),
            "proj dropped at position 3 of 3."
        );
        assert_eq!(
            a.dropped("proj", 0, 2, 3),
            "proj dropped at position 1 of 3."
        );
    }

    #[test]
    fn cancel_says_it_went_back() {
        let mut a = Announcer::default();
        a.start("proj", 0, 3);
        assert_eq!(
            a.cancelled("proj"),
            "Reorder cancelled. proj is back where it was."
        );
    }

    #[test]
    fn a_new_drag_speaks_its_first_move_again() {
        let mut a = Announcer::default();
        a.start("proj", 1, 4);
        assert!(a.moved("proj", 4, 1, 4).is_some());
        a.cancelled("proj");
        a.start("proj", 1, 4);
        assert!(
            a.moved("proj", 4, 1, 4).is_some(),
            "spoken again after a new pickup"
        );
    }
}
