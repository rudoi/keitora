//! Keyboard movement across the board's cards: from the selected card (or none) and an arrow,
//! Home or End, the card to select next.
//!
//! The board shows its lanes left to right: the Open lane (a vertical list), then one row per
//! worktree (its cards wrap horizontally), then the Done lane (vertical, when shown). A row's
//! cards may carry their horizontal centre, so moving between rows lands on the card nearest
//! the one left; without it, the same position (clamped). Empty lanes are skipped, and a move
//! with nowhere to go is no move.

/// How a lane lays out its cards.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LaneKind {
    /// A side lane (Open on the left, Done on the right): cards top to bottom.
    Side,
    /// A worktree row: cards left to right, wrapping.
    Row,
}

/// One card as navigation sees it: its task id and, in a row, its horizontal centre.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct NavCard {
    pub id: i64,
    pub x: Option<f32>,
}

impl NavCard {
    pub fn new(id: i64) -> Self {
        NavCard { id, x: None }
    }

    #[cfg(test)]
    pub fn at(id: i64, x: f32) -> Self {
        NavCard { id, x: Some(x) }
    }
}

/// A lane's visible cards, in order.
#[derive(Clone, Debug, PartialEq)]
pub struct NavLane {
    pub kind: LaneKind,
    pub cards: Vec<NavCard>,
}

/// The board as navigation sees it: its lanes left to right, and the row the viewport shows
/// first (where a move from a side lane into the rows lands), as an index into `lanes`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct NavBoard {
    pub lanes: Vec<NavLane>,
    pub top_row: Option<usize>,
}

/// A navigation key.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Move {
    Up,
    Down,
    Left,
    Right,
    Home,
    End,
}

impl Move {
    /// The move a key names (`up`, `down`, `left`, `right`, `home`, `end`), if any.
    pub fn from_key(key: &str) -> Option<Move> {
        Some(match key {
            "up" => Move::Up,
            "down" => Move::Down,
            "left" => Move::Left,
            "right" => Move::Right,
            "home" => Move::Home,
            "end" => Move::End,
            _ => return None,
        })
    }
}

impl NavBoard {
    /// The card `mv` selects from `current`; `None` when there's nowhere to go. With no
    /// current card (or one not shown), any move selects the board's first card.
    pub fn next(&self, current: Option<i64>, mv: Move) -> Option<i64> {
        let Some((lane, ix)) = current.and_then(|id| self.find(id)) else {
            return self.first_card();
        };
        let cards = &self.lanes[lane].cards;
        let target = match (self.lanes[lane].kind, mv) {
            (_, Move::Home) => cards.first().map(|c| c.id),
            (_, Move::End) => cards.last().map(|c| c.id),
            (LaneKind::Side, Move::Up) | (LaneKind::Row, Move::Left) if ix > 0 => {
                Some(cards[ix - 1].id)
            }
            (LaneKind::Side, Move::Down) | (LaneKind::Row, Move::Right) if ix + 1 < cards.len() => {
                Some(cards[ix + 1].id)
            }
            (LaneKind::Side, Move::Up | Move::Down) => None,
            (LaneKind::Row, Move::Up) => self.row_neighbour(lane, ix, -1),
            (LaneKind::Row, Move::Down) => self.row_neighbour(lane, ix, 1),
            (_, Move::Left) => self.cross(lane, -1),
            (_, Move::Right) => self.cross(lane, 1),
        };
        target.filter(|id| Some(*id) != current)
    }

    /// The lane and position of card `id`.
    fn find(&self, id: i64) -> Option<(usize, usize)> {
        self.lanes
            .iter()
            .enumerate()
            .find_map(|(lane, l)| l.cards.iter().position(|c| c.id == id).map(|ix| (lane, ix)))
    }

    /// The first card of the first lane that has one.
    fn first_card(&self) -> Option<i64> {
        self.lanes
            .iter()
            .find_map(|l| l.cards.first())
            .map(|c| c.id)
    }

    /// From card `ix` of row `lane`, the nearest card of the next row with cards in
    /// direction `step` (-1 up, +1 down); none past the first or last row.
    fn row_neighbour(&self, lane: usize, ix: usize, step: isize) -> Option<i64> {
        let from = self.lanes[lane].cards[ix];
        let mut at = lane as isize + step;
        while let Some(l) = usize::try_from(at).ok().and_then(|i| self.lanes.get(i)) {
            if l.kind != LaneKind::Row {
                return None;
            }
            if !l.cards.is_empty() {
                return Some(nearest(&l.cards, from, ix).id);
            }
            at += step;
        }
        None
    }

    /// Leaving lane `lane` sideways (`step` -1 left, +1 right): from a row, the side lane on
    /// that side; from a side lane, the rows (at the first shown row with cards), else the
    /// side lane across them. The target lane's first card.
    fn cross(&self, lane: usize, step: isize) -> Option<i64> {
        let kind = self.lanes[lane].kind;
        let mut at = lane as isize + step;
        if kind == LaneKind::Side {
            // Into the rows: the first shown row with cards, else any row with cards in
            // that direction.
            if let Some(top) = self.top_row.filter(|&t| {
                self.lanes
                    .get(t)
                    .is_some_and(|l| l.kind == LaneKind::Row && !l.cards.is_empty())
                    && (t as isize - lane as isize).signum() == step
            }) {
                return self.lanes[top].cards.first().map(|c| c.id);
            }
        }
        while let Some(l) = usize::try_from(at).ok().and_then(|i| self.lanes.get(i)) {
            let wanted = match kind {
                LaneKind::Row => l.kind == LaneKind::Side,
                LaneKind::Side => true,
            };
            if wanted && !l.cards.is_empty() {
                return l.cards.first().map(|c| c.id);
            }
            at += step;
        }
        None
    }
}

/// The card of `cards` nearest `from` (by horizontal centre when both have one, else by
/// position `ix`, clamped).
fn nearest(cards: &[NavCard], from: NavCard, ix: usize) -> NavCard {
    match from.x {
        Some(x) if cards.iter().all(|c| c.x.is_some()) => *cards
            .iter()
            .min_by(|a, b| {
                let da = (a.x.unwrap_or(x) - x).abs();
                let db = (b.x.unwrap_or(x) - x).abs();
                da.total_cmp(&db)
            })
            .expect("a row with cards"),
        _ => cards[ix.min(cards.len() - 1)],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn side(ids: &[i64]) -> NavLane {
        NavLane {
            kind: LaneKind::Side,
            cards: ids.iter().map(|&id| NavCard::new(id)).collect(),
        }
    }

    fn row(ids: &[i64]) -> NavLane {
        NavLane {
            kind: LaneKind::Row,
            cards: ids.iter().map(|&id| NavCard::new(id)).collect(),
        }
    }

    fn row_at(cards: &[(i64, f32)]) -> NavLane {
        NavLane {
            kind: LaneKind::Row,
            cards: cards.iter().map(|&(id, x)| NavCard::at(id, x)).collect(),
        }
    }

    /// Open [1, 2, 3] | rows alpha [10, 11, 12], bravo [], charlie [30] | Done [90, 91].
    fn board() -> NavBoard {
        NavBoard {
            lanes: vec![
                side(&[1, 2, 3]),
                row(&[10, 11, 12]),
                row(&[]),
                row(&[30]),
                side(&[90, 91]),
            ],
            top_row: Some(1),
        }
    }

    use Move::*;

    #[test]
    fn with_nothing_selected_any_move_selects_the_first_card() {
        let b = board();
        for mv in [Up, Down, Left, Right, Home, End] {
            assert_eq!(b.next(None, mv), Some(1), "{mv:?}");
        }
        // A selection that isn't shown (filtered, or in a hidden Done lane) restarts too.
        assert_eq!(b.next(Some(777), Down), Some(1));
        // With an empty Open lane, the first row's card.
        let mut b = board();
        b.lanes[0].cards.clear();
        assert_eq!(b.next(None, Down), Some(10));
        // An empty board has nothing.
        assert_eq!(NavBoard::default().next(None, Down), None);
    }

    #[test]
    fn a_side_lane_moves_up_and_down_and_clamps() {
        let b = board();
        assert_eq!(b.next(Some(1), Down), Some(2));
        assert_eq!(b.next(Some(3), Up), Some(2));
        assert_eq!(b.next(Some(3), Down), None);
        assert_eq!(b.next(Some(1), Up), None);
        assert_eq!(b.next(Some(2), Home), Some(1));
        assert_eq!(b.next(Some(2), End), Some(3));
        assert_eq!(b.next(Some(1), Home), None, "already there");
    }

    #[test]
    fn a_row_steps_left_and_right_and_crosses_to_the_side_lanes() {
        let b = board();
        assert_eq!(b.next(Some(10), Right), Some(11));
        assert_eq!(b.next(Some(11), Left), Some(10));
        assert_eq!(b.next(Some(10), Left), Some(1), "into Open");
        assert_eq!(b.next(Some(12), Right), Some(90), "into Done");
        assert_eq!(b.next(Some(11), Home), Some(10));
        assert_eq!(b.next(Some(11), End), Some(12));
    }

    #[test]
    fn rows_step_up_and_down_skipping_empty_rows_and_clamp() {
        let b = board();
        assert_eq!(b.next(Some(11), Down), Some(30), "bravo is empty");
        assert_eq!(b.next(Some(30), Up), Some(10), "same position, clamped");
        assert_eq!(b.next(Some(10), Up), None, "the first row");
        assert_eq!(b.next(Some(30), Down), None, "the last row");
    }

    #[test]
    fn between_rows_the_nearest_centre_wins() {
        let b = NavBoard {
            lanes: vec![
                row_at(&[(10, 100.0), (11, 300.0), (12, 500.0)]),
                row_at(&[(20, 180.0), (21, 460.0)]),
            ],
            top_row: Some(0),
        };
        assert_eq!(b.next(Some(12), Down), Some(21));
        assert_eq!(b.next(Some(10), Down), Some(20));
        assert_eq!(b.next(Some(21), Up), Some(12));
    }

    #[test]
    fn a_side_lane_crosses_into_the_shown_rows() {
        let mut b = board();
        assert_eq!(b.next(Some(2), Right), Some(10), "the top shown row");
        b.top_row = Some(3);
        assert_eq!(b.next(Some(2), Right), Some(30), "scrolled: charlie first");
        assert_eq!(b.next(Some(90), Left), Some(30));
        // A top row that is empty: the nearest row with cards that way.
        b.top_row = Some(2);
        assert_eq!(b.next(Some(2), Right), Some(10));
        assert_eq!(b.next(Some(90), Left), Some(30));
        // Nothing past the outer edges.
        assert_eq!(b.next(Some(1), Left), None);
        assert_eq!(b.next(Some(91), Right), None);
    }

    #[test]
    fn with_no_rows_the_side_lanes_reach_each_other() {
        let b = NavBoard {
            lanes: vec![side(&[1]), row(&[]), side(&[90])],
            top_row: Some(1),
        };
        assert_eq!(b.next(Some(1), Right), Some(90));
        assert_eq!(b.next(Some(90), Left), Some(1));
    }

    #[test]
    fn only_a_done_lane_still_moves_within_it() {
        let b = NavBoard {
            lanes: vec![side(&[]), side(&[90, 91])],
            top_row: None,
        };
        assert_eq!(b.next(None, Down), Some(90));
        assert_eq!(b.next(Some(90), Down), Some(91));
        assert_eq!(b.next(Some(90), Left), None);
    }

    #[test]
    fn keys_name_moves() {
        assert_eq!(Move::from_key("up"), Some(Up));
        assert_eq!(Move::from_key("end"), Some(End));
        assert_eq!(Move::from_key("enter"), None);
    }
}
