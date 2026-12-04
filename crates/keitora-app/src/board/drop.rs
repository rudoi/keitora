//! Where a dragged card is, as plain data: the lanes and rows as they were laid out at
//! the last prepaint, and which of them the pointer is over.
//!
//! The board records the side lanes' boxes, the rows area (the scrolling column of
//! worktree rows) and each row's vertical span, with the rows' scroll offset at the
//! time. While the rows scroll under a still pointer, the spans are shifted by the
//! scroll instead of waiting for the next frame, as the rail's drag does.
//!
//! The target is the lane under the pointer. dnd-kit picks the droppable that overlaps
//! the lifted copy most (`rectIntersection`); a pointer test is what GPUI's own drop
//! targets use, and it is the same everywhere but along a lane's edge.
//!
//! The rows are kept by index (the store's row order), so recording them at every
//! prepaint copies spans only, and only when they moved.

use crate::rail::drop::VSpan;

/// A box in window coordinates.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Rect {
    pub left: f32,
    pub top: f32,
    pub right: f32,
    pub bottom: f32,
}

impl Rect {
    pub fn new(left: f32, top: f32, right: f32, bottom: f32) -> Self {
        Rect {
            left,
            top,
            right,
            bottom,
        }
    }

    pub fn contains(&self, x: f32, y: f32) -> bool {
        x >= self.left && x < self.right && y >= self.top && y < self.bottom
    }
}

/// The board's drop targets as laid out at the last prepaint.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct DropGeometry {
    /// The Open lane's column, when it shows.
    pub open: Option<Rect>,
    /// The Done lane's column, when it shows (never a target, but a drop there is one
    /// that does nothing rather than one that missed).
    pub done: Option<Rect>,
    /// The visible rows area (the scroll container).
    pub rows_view: Option<Rect>,
    /// Each row's vertical span, in the store's row order.
    pub rows: Vec<VSpan>,
    /// The rows' scroll offset (`<= 0`) when the spans were measured.
    pub scroll_y: f32,
}

/// A lane under the pointer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Target {
    Open,
    Done,
    /// The worktree row at this index.
    Row(usize),
}

impl DropGeometry {
    /// The rows' scroll offset that shows row `ix` whole with the least change from
    /// `scroll_y` (`<= 0`), or `None` when it already shows or isn't measured. The caller
    /// clamps it to the scroll's range.
    pub fn reveal_row(&self, ix: usize, scroll_y: f32) -> Option<f32> {
        let view = self.rows_view?;
        let span = self.rows.get(ix)?;
        let shift = scroll_y - self.scroll_y;
        let (top, bottom) = (span.top + shift, span.bottom + shift);
        // A row taller than the view shows from its top (aligning either edge in turn
        // would swing it back and forth).
        if bottom - top > view.bottom - view.top {
            return ((top - view.top).abs() > 0.5).then_some(scroll_y + (view.top - top));
        }
        if top < view.top {
            Some(scroll_y + (view.top - top))
        } else if bottom > view.bottom {
            Some(scroll_y - (bottom - view.bottom))
        } else {
            None
        }
    }

    /// The first row the rows area shows at `scroll_y` (its index).
    pub fn top_row(&self, scroll_y: f32) -> Option<usize> {
        let view = self.rows_view?;
        let shift = scroll_y - self.scroll_y;
        self.rows
            .iter()
            .position(|s| s.bottom + shift > view.top + 0.5)
    }

    /// The lane under the pointer at (`x`, `y`) with the rows scrolled to `scroll_y`, or
    /// `None` over anything else. A row only counts inside the visible rows area.
    pub fn target(&self, x: f32, y: f32, scroll_y: f32) -> Option<Target> {
        if self.open.is_some_and(|r| r.contains(x, y)) {
            return Some(Target::Open);
        }
        if self.done.is_some_and(|r| r.contains(x, y)) {
            return Some(Target::Done);
        }
        let view = self.rows_view?;
        if !view.contains(x, y) {
            return None;
        }
        let d = scroll_y - self.scroll_y;
        self.rows
            .iter()
            .position(|s| y >= s.top + d && y < s.bottom + d)
            .map(Target::Row)
    }

    /// Record the rows as laid out now, at `scroll_y`; false (and nothing copied) when
    /// they are where they were.
    pub fn record_rows(
        &mut self,
        spans: impl ExactSizeIterator<Item = VSpan> + Clone,
        scroll_y: f32,
    ) -> bool {
        if self.scroll_y == scroll_y
            && self.rows.len() == spans.len()
            && self.rows.iter().copied().eq(spans.clone())
        {
            return false;
        }
        self.rows.clear();
        self.rows.extend(spans);
        self.scroll_y = scroll_y;
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rows_geom() -> DropGeometry {
        DropGeometry {
            rows_view: Some(Rect::new(0.0, 100.0, 500.0, 356.0)),
            rows: (0..5)
                .map(|i| VSpan::new(100.0 + 128.0 * i as f32, 228.0 + 128.0 * i as f32))
                .collect(),
            scroll_y: 0.0,
            ..DropGeometry::default()
        }
    }

    #[test]
    fn revealing_a_row_scrolls_the_least_and_only_when_needed() {
        let g = rows_geom();
        assert_eq!(g.reveal_row(0, 0.0), None, "shows");
        assert_eq!(g.reveal_row(1, 0.0), None, "shows whole (228..356)");
        // Row 2 (356..484) is below: scroll so its bottom meets the view's.
        assert_eq!(g.reveal_row(2, 0.0), Some(-128.0));
        // Scrolled down by 256 (measured at 0): row 0 is above.
        assert_eq!(g.reveal_row(0, -256.0), Some(0.0));
        assert_eq!(g.reveal_row(9, 0.0), None, "no such row");
        assert_eq!(
            DropGeometry::default().reveal_row(0, 0.0),
            None,
            "not measured"
        );
    }

    #[test]
    fn a_row_taller_than_the_view_shows_from_its_top() {
        let g = DropGeometry {
            rows_view: Some(Rect::new(0.0, 100.0, 500.0, 200.0)),
            rows: vec![VSpan::new(100.0, 228.0), VSpan::new(228.0, 356.0)],
            scroll_y: 0.0,
            ..DropGeometry::default()
        };
        assert_eq!(g.reveal_row(0, 0.0), None, "its top shows");
        assert_eq!(g.reveal_row(1, 0.0), Some(-128.0), "to its top");
        assert_eq!(g.reveal_row(1, -128.0), None, "and stays");
    }

    #[test]
    fn the_top_row_follows_the_scroll() {
        let g = rows_geom();
        assert_eq!(g.top_row(0.0), Some(0));
        assert_eq!(g.top_row(-128.0), Some(1));
        assert_eq!(g.top_row(-200.0), Some(1), "row 1 still partly shows");
    }

    // Open at x 0..240, the rows area at 260..900 (y 50..450), Done at 920..1160.
    fn geom() -> DropGeometry {
        DropGeometry {
            open: Some(Rect::new(0.0, 50.0, 240.0, 600.0)),
            done: Some(Rect::new(920.0, 50.0, 1160.0, 600.0)),
            rows_view: Some(Rect::new(260.0, 50.0, 900.0, 450.0)),
            rows: vec![
                VSpan::new(50.0, 178.0),
                VSpan::new(178.0, 306.0),
                VSpan::new(306.0, 434.0),
                VSpan::new(434.0, 562.0),
            ],
            scroll_y: 0.0,
        }
    }

    fn at(x: f32, y: f32, scroll: f32) -> Option<Target> {
        geom().target(x, y, scroll)
    }

    #[test]
    fn the_pointer_picks_a_side_lane_or_a_row() {
        assert_eq!(at(100.0, 300.0, 0.0), Some(Target::Open));
        assert_eq!(at(1000.0, 300.0, 0.0), Some(Target::Done));
        assert_eq!(at(500.0, 60.0, 0.0), Some(Target::Row(0)));
        assert_eq!(at(500.0, 200.0, 0.0), Some(Target::Row(1)));
        assert_eq!(at(500.0, 306.0, 0.0), Some(Target::Row(2)));
        // The gap between the columns, and the header above them.
        assert_eq!(at(250.0, 300.0, 0.0), None);
        assert_eq!(at(500.0, 20.0, 0.0), None);
    }

    #[test]
    fn a_row_counts_only_inside_the_visible_rows_area() {
        // The last row starts at 434 but the view ends at 450; below it is clipped.
        assert_eq!(at(500.0, 440.0, 0.0), Some(Target::Row(3)));
        assert_eq!(at(500.0, 500.0, 0.0), None);
    }

    #[test]
    fn rows_scrolled_since_the_layout_are_shifted() {
        // Scrolled down 128 px: the second row is where the first was.
        assert_eq!(at(500.0, 60.0, -128.0), Some(Target::Row(1)));
        assert_eq!(at(500.0, 440.0, -128.0), None, "past the last row's end");
        let mut g = geom();
        g.scroll_y = -128.0;
        assert_eq!(g.target(500.0, 60.0, -128.0), Some(Target::Row(0)));
    }

    #[test]
    fn missing_lanes_are_never_targets() {
        let g = DropGeometry {
            rows: vec![VSpan::new(0.0, 100.0)],
            ..DropGeometry::default()
        };
        assert_eq!(g.target(10.0, 10.0, 0.0), None, "no rows area recorded yet");
    }

    #[test]
    fn recording_the_rows_copies_only_when_they_moved() {
        let mut g = geom();
        let spans = g.rows.clone();
        assert!(!g.record_rows(spans.iter().copied(), 0.0), "unchanged");
        assert!(g.record_rows(spans.iter().copied(), -10.0), "scrolled");
        assert_eq!(g.scroll_y, -10.0);
        assert!(
            g.record_rows(spans[..2].iter().copied(), -10.0),
            "a row went"
        );
        assert_eq!(g.rows.len(), 2);
    }
}
