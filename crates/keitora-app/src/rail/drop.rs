//! Where a dragged project group would land (`src/lib/railDrop.ts`). The rail measures the
//! group headers and works out an insertion slot (`0..=n`, the gap before group `slot`)
//! from the lifted chip's vertical centre, then draws a line in that gap. Pure, over
//! vertical spans in one coordinate space.

/// A vertical extent.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct VSpan {
    pub top: f32,
    pub bottom: f32,
}

impl VSpan {
    pub fn new(top: f32, bottom: f32) -> Self {
        VSpan { top, bottom }
    }

    pub fn mid(self) -> f32 {
        (self.top + self.bottom) / 2.0
    }
}

/// The slot for a chip centred at `y`: before the first header whose midpoint lies below
/// `y`, else after the last. Headers, not whole cards, so a drag past a tall open group
/// stays short.
pub fn insertion_index(heads: &[VSpan], y: f32) -> usize {
    heads
        .iter()
        .position(|h| y < h.mid())
        .unwrap_or(heads.len())
}

/// A slot that leaves the group at index `from` where it already is.
pub fn is_noop_slot(slot: usize, from: usize) -> bool {
    slot == from || slot == from + 1
}

/// The index the group at `from` ends up at when dropped into `slot`.
pub fn landing_index(slot: usize, from: usize) -> usize {
    if slot > from {
        slot - 1
    } else {
        slot
    }
}

/// How far outside the first or last card the drop line sits, in px.
pub const EDGE: f32 = 3.0;

/// The drop line's vertical centre relative to `list_top`, for `slot` among the cards: the
/// middle of the gap between cards, or just outside the first or last card. `None` with
/// no cards. Out-of-range slots clamp.
pub fn line_offset(cards: &[VSpan], slot: i64, list_top: f32) -> Option<f32> {
    let n = cards.len();
    if n == 0 {
        return None;
    }
    let s = slot.clamp(0, n as i64) as usize;
    Some(if s == 0 {
        cards[0].top - EDGE - list_top
    } else if s == n {
        cards[n - 1].bottom + EDGE - list_top
    } else {
        (cards[s - 1].bottom + cards[s].top) / 2.0 - list_top
    })
}

/// The next slot from `slot` in direction `dir` (+1 or -1) that actually moves the group
/// at `from`, among `n` groups; stays at `slot` when there is nowhere further to go.
pub fn step_slot(slot: usize, dir: i32, from: usize, n: usize) -> usize {
    let mut s = slot as i64 + i64::from(dir);
    while s >= 0 && s <= n as i64 {
        if !is_noop_slot(s as usize, from) {
            return s as usize;
        }
        s += i64::from(dir);
    }
    slot
}

/// A chip centre `y` that `insertion_index` maps to `slot`. `None` with no headers.
#[cfg_attr(
    not(any(test, feature = "perf", feature = "screenshot")),
    allow(dead_code)
)]
pub fn slot_target_y(heads: &[VSpan], slot: i64) -> Option<f32> {
    let n = heads.len();
    if n == 0 {
        return None;
    }
    let s = slot.clamp(0, n as i64) as usize;
    Some(if s == 0 {
        heads[0].top
    } else if s == n {
        heads[n - 1].bottom
    } else {
        (heads[s - 1].mid() + heads[s].mid()) / 2.0
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    // A collapsed group, an open one (tall card, header on top), a collapsed one.
    fn heads() -> [VSpan; 3] {
        [
            VSpan::new(0.0, 44.0),
            VSpan::new(50.0, 94.0),
            VSpan::new(300.0, 344.0),
        ]
    }
    fn cards() -> [VSpan; 3] {
        [
            VSpan::new(0.0, 44.0),
            VSpan::new(50.0, 294.0),
            VSpan::new(300.0, 344.0),
        ]
    }

    #[test]
    fn lands_before_a_header_whose_midpoint_is_below_the_chip() {
        assert_eq!(insertion_index(&heads(), -10.0), 0);
        assert_eq!(insertion_index(&heads(), 21.0), 0);
        assert_eq!(insertion_index(&heads(), 23.0), 1);
    }

    #[test]
    fn lands_after_an_open_group_once_the_chip_clears_its_header() {
        assert_eq!(insertion_index(&heads(), 80.0), 2);
        assert_eq!(insertion_index(&heads(), 250.0), 2);
    }

    #[test]
    fn lands_at_the_end_below_the_last_midpoint() {
        assert_eq!(insertion_index(&heads(), 330.0), 3);
        assert_eq!(insertion_index(&heads(), 9999.0), 3);
    }

    #[test]
    fn insertion_is_0_for_an_empty_list() {
        assert_eq!(insertion_index(&[], 10.0), 0);
    }

    #[test]
    fn noop_is_the_slot_just_before_and_after_the_group() {
        assert!(is_noop_slot(1, 1));
        assert!(is_noop_slot(2, 1));
        assert!(!is_noop_slot(0, 1));
        assert!(!is_noop_slot(3, 1));
    }

    #[test]
    fn landing_is_the_slot_up_one_less_down_and_in_place_for_noop() {
        assert_eq!(landing_index(0, 2), 0);
        assert_eq!(landing_index(4, 2), 3);
        assert_eq!(landing_index(2, 2), 2);
        assert_eq!(landing_index(3, 2), 2);
    }

    #[test]
    fn line_centres_in_the_gap_relative_to_the_list() {
        assert_eq!(line_offset(&cards(), 1, 0.0), Some(47.0));
        assert_eq!(line_offset(&cards(), 2, 0.0), Some(297.0));
        assert_eq!(line_offset(&cards(), 2, 100.0), Some(197.0));
    }

    #[test]
    fn line_sits_just_outside_the_first_and_last_card() {
        assert_eq!(line_offset(&cards(), 0, 0.0), Some(-3.0));
        assert_eq!(line_offset(&cards(), 3, 0.0), Some(347.0));
    }

    #[test]
    fn line_clamps_out_of_range_slots_and_is_none_without_cards() {
        assert_eq!(line_offset(&cards(), -4, 0.0), Some(-3.0));
        assert_eq!(line_offset(&cards(), 9, 0.0), Some(347.0));
        assert_eq!(line_offset(&[], 0, 0.0), None);
    }

    #[test]
    fn step_skips_the_two_noop_slots() {
        assert_eq!(step_slot(2, 1, 1, 3), 3);
        assert_eq!(step_slot(2, -1, 1, 3), 0);
        assert_eq!(step_slot(1, 1, 1, 3), 3);
    }

    #[test]
    fn step_moves_one_slot_at_a_time_away_from_the_group() {
        assert_eq!(step_slot(0, 1, 3, 5), 1);
        assert_eq!(step_slot(1, 1, 3, 5), 2);
        assert_eq!(step_slot(2, 1, 3, 5), 5);
    }

    #[test]
    fn step_stays_put_at_either_end() {
        assert_eq!(step_slot(0, -1, 2, 3), 0);
        assert_eq!(step_slot(3, 1, 0, 3), 3);
        assert_eq!(step_slot(3, 1, 2, 3), 3);
    }

    #[test]
    fn step_goes_nowhere_with_a_single_group() {
        assert_eq!(step_slot(1, 1, 0, 1), 1);
        assert_eq!(step_slot(1, -1, 0, 1), 1);
    }

    #[test]
    fn slot_target_maps_back_through_insertion_index() {
        let h = heads();
        for s in 0..=h.len() {
            let y = slot_target_y(&h, s as i64).unwrap();
            assert_eq!(insertion_index(&h, y), s);
        }
    }

    #[test]
    fn slot_target_is_none_without_headers() {
        assert_eq!(slot_target_y(&[], 0), None);
    }
}
