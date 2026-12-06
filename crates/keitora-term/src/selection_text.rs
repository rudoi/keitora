//! Rebuilding a terminal selection as text, with soft-wrapped rows rejoined,
//! ported from the earlier TypeScript `selectionText` over [`RowReader`].
//!
//! Columns are cell boundaries (`x` runs `0..=cols`, between cells) and a wide
//! glyph counts as two cells. Rows are `i64` so a selection can run past the
//! screen's edges, onto rows kept as they scrolled off (see
//! [`crate::selection`]). The TS code walks UTF-16 units; this walks chars over
//! the byte map [`crate::buffer_text`] gives, which selects the same glyphs.

use std::borrow::Borrow;

use crate::buffer_text::{buffer_row_cells, is_blank, is_filled, RowCells};
use crate::rows::RowReader;

/// A cell boundary: `x` runs `0..=cols` (between cells), `y` is a row (it may
/// lie above or below the screen).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct CellPoint {
    pub x: usize,
    pub y: i64,
}

impl CellPoint {
    pub const fn new(x: usize, y: i64) -> Self {
        Self { x, y }
    }
}

/// A selection's bounds, ordered (start first); `end.x` is exclusive, as xterm
/// reports it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct SelectionRange {
    pub start: CellPoint,
    pub end: CellPoint,
}

impl SelectionRange {
    pub const fn new(sx: usize, sy: i64, ex: usize, ey: i64) -> Self {
        Self {
            start: CellPoint::new(sx, sy),
            end: CellPoint::new(ex, ey),
        }
    }
}

/// The line separator copied text uses: CRLF on Windows, LF elsewhere (as xterm does).
pub fn copy_eol(is_windows: bool) -> &'static str {
    if is_windows {
        "\r\n"
    } else {
        "\n"
    }
}

/// The mouse button of a press, as the DOM numbers them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PressButton {
    Left,
    Middle,
    Right,
}

/// Whether a selection is a rectangle after a mouse press, given whether it was
/// one before. A plain left press starts a new selection, a rectangle when Alt is
/// held; a Shift+click extends the current one and any other button (a right
/// click) leaves it alone.
pub fn rect_selection_after_press(rect: bool, button: PressButton, alt: bool, shift: bool) -> bool {
    if button == PressButton::Left && !shift {
        alt
    } else {
        rect
    }
}

/// The selected part of a row: the glyphs overlapping cells `[from, to)`. The row
/// is read as joining the next, so a padding cell before a wrapped wide glyph is
/// skipped; when the row does not join, that cell would only have been a
/// trailing space, which the logical line's right-trim drops anyway.
pub(crate) fn row_segment(row: &RowCells, from: usize, to: usize) -> String {
    let RowCells { text, cell_at } = row;
    let mut out = String::new();
    for (i, c) in text.char_indices() {
        let x = cell_at.get(i).copied().unwrap_or_default();
        let mut j = i + c.len_utf8();
        while j < text.len() && cell_at.get(j).is_some_and(|&n| n <= x) {
            j += 1;
        }
        let next = cell_at.get(j).copied().unwrap_or(usize::MAX);
        // A wide glyph is kept when either of its cells is in range.
        if x < to && next > from {
            out.push(if c == '\u{a0}' { ' ' } else { c });
        }
    }
    out
}

/// One row as copying needs it, so a row can still be copied after it has left
/// the screen: its cells, whether it continues the row above (wrapped), and
/// whether it is filled to its last cell.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RowSnapshot {
    pub cells: RowCells,
    pub wrapped: bool,
    pub filled: bool,
}

/// Snapshot reader row `y` (`cols` wide).
pub fn snapshot_row(buf: &dyn RowReader, y: usize, cols: usize) -> RowSnapshot {
    RowSnapshot {
        cells: buffer_row_cells(buf, y, cols, true),
        wrapped: buf.wrapped(y),
        filled: is_filled(buf, y, cols),
    }
}

/// The text of `range` over rows from `row_at`, one logical line per run of
/// joined rows. Row `y` joins the next when the next row's selected part is not
/// blank (blank rows are kept exactly) and the next row is marked wrapped or row
/// `y` is filled. Each logical line is right-trimmed of spaces; lines are
/// separated by `eol`. A row `row_at` lacks reads as blank.
pub fn rows_to_text<R, F>(
    row_at: F,
    cols: usize,
    range: Option<SelectionRange>,
    eol: &str,
) -> String
where
    R: Borrow<RowSnapshot>,
    F: Fn(i64) -> Option<R>,
{
    let Some(SelectionRange { start, end }) = range else {
        return String::new();
    };
    let segment_of = |y: i64| -> String {
        row_at(y)
            .map(|row| {
                let from = if y == start.y { start.x } else { 0 };
                let to = if y == end.y { end.x } else { cols };
                row_segment(&row.borrow().cells, from, to)
            })
            .unwrap_or_default()
    };
    let mut lines: Vec<String> = Vec::new();
    let mut current = String::new();
    // Each row is read once: the next row's segment decides the join, then is the next row's.
    let mut segment = segment_of(start.y);
    let mut y = start.y;
    while y <= end.y {
        let mut joins = false;
        let mut next = String::new();
        if y < end.y {
            next = segment_of(y + 1);
            joins = !is_blank(&next)
                && (row_at(y + 1).is_some_and(|r| r.borrow().wrapped)
                    || row_at(y).is_some_and(|r| r.borrow().filled));
        }
        current.push_str(&segment);
        segment = next;
        y += 1;
        if joins {
            continue;
        }
        lines.push(current.trim_end_matches(' ').to_string());
        current.clear();
    }
    lines.join(eol)
}

/// The text of `range` in `buf`; see [`rows_to_text`]. Rows outside the reader
/// read as blank.
pub fn selection_to_text(
    buf: &dyn RowReader,
    cols: usize,
    range: Option<SelectionRange>,
    eol: &str,
) -> String {
    rows_to_text(
        |y| usize::try_from(y).ok().map(|y| snapshot_row(buf, y, cols)),
        cols,
        range,
        eol,
    )
}

/// A selection moved `delta` rows down (negative: up) along with the text under
/// it, clipped to a `rows`×`cols` viewport. `None` when none of it is left on
/// screen.
pub fn shift_selection(
    range: SelectionRange,
    delta: i64,
    rows: usize,
    cols: usize,
) -> Option<SelectionRange> {
    let rows = rows as i64;
    let mut start = CellPoint::new(range.start.x, range.start.y + delta);
    let mut end = CellPoint::new(range.end.x, range.end.y + delta);
    if end.y < 0 || start.y >= rows {
        return None;
    }
    if start.y < 0 {
        start = CellPoint::new(0, 0);
    }
    if end.y >= rows {
        end = CellPoint::new(cols, rows - 1);
    }
    if end.y == start.y && end.x <= start.x {
        return None;
    }
    Some(SelectionRange { start, end })
}

/// The cells a range covers, row-major (xterm's `select` length).
pub fn selection_length(range: SelectionRange, cols: usize) -> i64 {
    (range.end.y - range.start.y) * cols as i64 + range.end.x as i64 - range.start.x as i64
}

/// Whether two selection ranges cover the same cells (both absent counts as equal).
pub fn same_selection(a: Option<SelectionRange>, b: Option<SelectionRange>) -> bool {
    a == b
}

/// The selection between two cell boundaries, whichever comes first.
pub fn range_between(a: CellPoint, b: CellPoint) -> SelectionRange {
    let a_first = a.y < b.y || (a.y == b.y && a.x <= b.x);
    let (start, end) = if a_first { (a, b) } else { (b, a) };
    SelectionRange { start, end }
}

/// The screen's bounds in window pixels.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ScreenRect {
    pub left: f32,
    pub top: f32,
    pub width: f32,
    pub height: f32,
}

/// The cell boundary under a pointer, as xterm picks one for a selection: the
/// nearest gap between cells across, the row it is in down. Clamped to the screen.
pub fn boundary_at(px: f32, py: f32, screen: ScreenRect, cols: usize, rows: usize) -> CellPoint {
    let cols_f = cols.max(1) as f32;
    let rows_f = rows.max(1) as f32;
    let cell_w = screen.width / cols_f;
    let cell_h = screen.height / rows_f;
    // JS Math.round rounds halves up; f32::round rounds them away from zero.
    let x = ((px - screen.left) / cell_w + 0.5).floor();
    let y = ((py - screen.top) / cell_h).floor();
    // An infinite coordinate (a zero-sized screen) clamps like JS; NaN reads as 0.
    let x = if x.is_nan() {
        0.0
    } else {
        x.clamp(0.0, cols_f)
    };
    let y = if y.is_nan() {
        0.0
    } else {
        y.clamp(0.0, (rows_f - 1.0).max(0.0))
    };
    CellPoint::new(x as usize, y as i64)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rows::{CellView, FixtureRows};
    use std::collections::HashMap;

    const COLS: usize = 6;

    fn empty() -> CellView {
        CellView::new("", 1)
    }

    /// A row of `text`, one cell per character, padded to `COLS` with empty cells.
    fn row(text: &str) -> (Vec<CellView>, bool) {
        cells_row(
            text.chars()
                .map(|c| CellView::new(&c.to_string(), 1))
                .collect(),
        )
    }

    fn wrapped_row(text: &str) -> (Vec<CellView>, bool) {
        (row(text).0, true)
    }

    fn cells_row(mut cells: Vec<CellView>) -> (Vec<CellView>, bool) {
        while cells.len() < COLS {
            cells.push(empty());
        }
        (cells, false)
    }

    fn w(chars: &str, width: u8) -> CellView {
        CellView::new(chars, width)
    }

    /// A buffer of `rows`; only rows marked wrapped report it.
    fn fake(rows: Vec<(Vec<CellView>, bool)>) -> FixtureRows {
        let (cells, wraps): (Vec<_>, Vec<_>) = rows.into_iter().unzip();
        FixtureRows::with_wraps(cells, wraps)
    }

    /// Whole rows `first..=last`.
    fn rows(first: i64, last: i64) -> SelectionRange {
        SelectionRange::new(0, first, COLS, last)
    }

    fn copy(buf: Vec<(Vec<CellView>, bool)>) -> String {
        let n = buf.len() as i64;
        copy_in(buf, Some(rows(0, n - 1)))
    }

    fn copy_in(buf: Vec<(Vec<CellView>, bool)>, range: Option<SelectionRange>) -> String {
        selection_to_text(&fake(buf), COLS, range, "\n")
    }

    fn r(sx: usize, sy: i64, ex: usize, ey: i64) -> Option<SelectionRange> {
        Some(SelectionRange::new(sx, sy, ex, ey))
    }

    // ---- selectionToText

    #[test]
    fn joins_rows_marked_wrapped_and_keeps_the_space_at_the_boundary() {
        assert_eq!(
            copy(vec![row("hello "), wrapped_row("world")]),
            "hello world"
        );
    }

    #[test]
    fn joins_a_full_width_row_onto_the_next_and_breaks_after_a_short_row() {
        assert_eq!(
            copy(vec![row("abcdef"), row("gh"), row("ij")]),
            "abcdefgh\nij"
        );
    }

    #[test]
    fn never_joins_onto_a_blank_row_and_keeps_blank_rows_exactly() {
        assert_eq!(copy(vec![row("abcdef"), row(""), row("b")]), "abcdef\n\nb");
        assert_eq!(
            copy(vec![row("abcdef"), row(""), row("   "), row(""), row("b")]),
            "abcdef\n\n\n\nb"
        );
        // A wrapped mark does not override the blank rule either.
        assert_eq!(
            copy(vec![row("abcdef"), wrapped_row(""), row("b")]),
            "abcdef\n\nb"
        );
    }

    #[test]
    fn keeps_leading_and_trailing_blank_rows() {
        assert_eq!(copy(vec![row(""), row("a"), row("")]), "\na\n");
    }

    #[test]
    fn does_not_treat_a_trailing_box_drawing_or_block_glyph_as_filled() {
        assert_eq!(copy(vec![row("──────"), row("text")]), "──────\ntext");
        assert_eq!(copy(vec![row("ab████"), row("text")]), "ab████\ntext");
        assert_eq!(copy(vec![row("│ ab │"), row("│ cd │")]), "│ ab │\n│ cd │");
        // An explicit wrap mark still joins.
        assert_eq!(copy(vec![row("──────"), wrapped_row("──")]), "────────");
    }

    #[test]
    fn joins_a_row_whose_last_two_cells_hold_a_wide_glyph() {
        let wide = cells_row(vec![
            w("a", 1),
            w("b", 1),
            w("c", 1),
            w("d", 1),
            w("你", 2),
            w("", 0),
        ]);
        assert_eq!(copy(vec![wide, row("ok")]), "abcd你ok");
    }

    #[test]
    fn joins_across_a_wide_glyph_wrapped_to_the_next_row_without_the_padding_cell() {
        let first = row("abcde"); // last cell empty: the wide glyph did not fit
        let next = cells_row(vec![w("你", 2), w("", 0), w("x", 1)]);
        assert_eq!(copy(vec![first.clone(), next]), "abcde你x");
        // Without the wide glyph the empty last cell is just a short row.
        assert_eq!(copy(vec![first, row("x")]), "abcde\nx");
    }

    #[test]
    fn trims_trailing_spaces_per_logical_line_and_turns_no_break_spaces_into_spaces() {
        assert_eq!(copy(vec![row("ab   "), row("c")]), "ab\nc");
        assert_eq!(copy(vec![row("a\u{a0}b\u{a0}")]), "a b");
        // A row of literal spaces to the last cell is not filled.
        assert_eq!(copy(vec![row("ab    "), row("c")]), "ab\nc");
    }

    #[test]
    fn cuts_partial_first_and_last_rows_by_cell_column() {
        let buf = vec![row("abcdef"), row("ghijkl"), row("mn")];
        assert_eq!(copy_in(buf, r(2, 0, 3, 2)), "cdefghijklmn");
        // end.x is exclusive.
        assert_eq!(
            copy_in(vec![row("abcdef"), row("gh")], r(4, 0, 1, 1)),
            "efg"
        );
    }

    #[test]
    fn gives_an_empty_last_segment_when_the_selection_ends_at_column_0() {
        assert_eq!(copy_in(vec![row("ab"), row("cd")], r(0, 0, 0, 1)), "ab\n");
    }

    #[test]
    fn does_not_join_onto_a_next_row_whose_selected_part_is_blank() {
        // Row 1's text is past end.x, so the full row 0 has nothing to join onto.
        assert_eq!(
            copy_in(vec![row("abcdef"), row("  xy")], r(0, 0, 2, 1)),
            "abcdef\n"
        );
    }

    #[test]
    fn selects_a_single_row_between_both_bounds() {
        assert_eq!(copy_in(vec![row("abcdef")], r(1, 0, 4, 0)), "bcd");
        assert_eq!(copy_in(vec![row("ab  ef")], r(1, 0, 4, 0)), "b");
    }

    #[test]
    fn includes_a_wide_glyph_when_either_of_its_cells_is_in_range() {
        let buf = || vec![cells_row(vec![w("a", 1), w("你", 2), w("", 0), w("b", 1)])];
        // Ends on the glyph's first cell.
        assert_eq!(copy_in(buf(), r(0, 0, 2, 0)), "a你");
        // Starts on the glyph's tail.
        assert_eq!(copy_in(buf(), r(2, 0, 4, 0)), "你b");
        // Misses it entirely.
        assert_eq!(copy_in(buf(), r(3, 0, 4, 0)), "b");
    }

    #[test]
    fn keeps_a_four_byte_glyph_whole() {
        let buf = vec![cells_row(vec![w("😀", 2), w("", 0), w("x", 1)])];
        assert_eq!(copy_in(buf, r(1, 0, 3, 0)), "😀x");
    }

    #[test]
    fn never_pulls_in_rows_outside_the_selection() {
        let buf = || vec![row("abcdef"), row("ghijkl"), row("more")];
        assert_eq!(copy_in(buf(), Some(rows(0, 1))), "abcdefghijkl");
        assert_eq!(copy_in(buf(), Some(rows(1, 2))), "ghijklmore");
    }

    #[test]
    fn reads_a_missing_row_as_empty() {
        assert_eq!(copy_in(vec![row("ab")], Some(rows(0, 2))), "ab\n\n");
    }

    #[test]
    fn separates_lines_with_the_given_eol() {
        let buf = fake(vec![row("a"), row("b")]);
        assert_eq!(
            selection_to_text(&buf, COLS, Some(rows(0, 1)), "\r\n"),
            "a\r\nb"
        );
        assert_eq!(
            selection_to_text(&buf, COLS, Some(rows(0, 1)), "\n"),
            "a\nb"
        );
    }

    #[test]
    fn returns_empty_text_without_a_range() {
        assert_eq!(copy_in(vec![row("a")], None), "");
        assert_eq!(
            selection_to_text(&fake(vec![row("a")]), COLS, None, "\n"),
            ""
        );
    }

    // ---- copyEol

    #[test]
    fn copy_eol_is_crlf_on_windows_and_lf_elsewhere() {
        assert_eq!(copy_eol(true), "\r\n");
        assert_eq!(copy_eol(false), "\n");
    }

    // ---- rectSelectionAfterPress

    use PressButton::{Left, Right};

    #[test]
    fn starts_a_rectangle_on_an_alt_left_press_and_plain_text_on_a_plain_one() {
        assert!(rect_selection_after_press(false, Left, true, false));
        assert!(!rect_selection_after_press(true, Left, false, false));
    }

    #[test]
    fn keeps_the_mode_on_a_shift_click_extending_the_selection() {
        assert!(rect_selection_after_press(true, Left, false, true));
        assert!(!rect_selection_after_press(false, Left, true, true));
    }

    #[test]
    fn keeps_the_mode_on_a_right_click() {
        assert!(rect_selection_after_press(true, Right, false, false));
        assert!(!rect_selection_after_press(false, Right, true, false));
        assert!(rect_selection_after_press(
            true,
            PressButton::Middle,
            false,
            false
        ));
    }

    // ---- shiftSelection

    fn range(sx: usize, sy: i64, ex: usize, ey: i64) -> SelectionRange {
        SelectionRange::new(sx, sy, ex, ey)
    }

    #[test]
    fn moves_the_selection_with_the_text_when_history_scrolls() {
        // Scrolling up 3 lines pushes the on-screen text 3 rows down.
        assert_eq!(
            shift_selection(range(2, 4, 7, 5), 3, 24, 80),
            Some(range(2, 7, 7, 8))
        );
        assert_eq!(
            shift_selection(range(2, 4, 7, 5), -2, 24, 80),
            Some(range(2, 2, 7, 3))
        );
    }

    #[test]
    fn leaves_an_unmoved_selection_as_it_is() {
        assert_eq!(
            shift_selection(range(0, 0, 5, 0), 0, 24, 80),
            Some(range(0, 0, 5, 0))
        );
    }

    #[test]
    fn clips_a_selection_partly_pushed_off_the_top_or_bottom() {
        assert_eq!(
            shift_selection(range(4, 1, 6, 3), -2, 24, 80),
            Some(range(0, 0, 6, 1))
        );
        assert_eq!(
            shift_selection(range(4, 20, 6, 22), 3, 24, 80),
            Some(range(4, 23, 80, 23))
        );
    }

    #[test]
    fn drops_a_selection_pushed_entirely_off_screen() {
        assert_eq!(shift_selection(range(0, 1, 5, 2), -3, 24, 80), None);
        assert_eq!(shift_selection(range(0, 20, 5, 22), 4, 24, 80), None);
    }

    #[test]
    fn drops_a_selection_whose_only_visible_part_is_empty() {
        // Ends at column 0 of the first row left on screen: nothing selected there.
        assert_eq!(shift_selection(range(5, 0, 0, 2), -2, 24, 80), None);
    }

    // ---- selectionLength

    #[test]
    fn selection_length_counts_cells_row_major_across_rows() {
        assert_eq!(selection_length(range(2, 1, 7, 1), 80), 5);
        assert_eq!(selection_length(range(78, 1, 3, 2), 80), 5);
    }

    // ---- sameSelection

    #[test]
    fn same_selection_compares_every_bound_and_two_absent_are_equal() {
        let a = Some(range(1, 2, 3, 4));
        assert!(same_selection(a, Some(range(1, 2, 3, 4))));
        assert!(!same_selection(a, Some(range(1, 2, 3, 5))));
        assert!(!same_selection(a, None));
        assert!(same_selection(None, None));
    }

    // ---- rangeBetween

    #[test]
    fn range_between_orders_the_two_points_whichever_way_the_drag_went() {
        let down = range_between(CellPoint::new(4, 2), CellPoint::new(1, 5));
        let up = range_between(CellPoint::new(1, 5), CellPoint::new(4, 2));
        assert_eq!(down, range(4, 2, 1, 5));
        assert_eq!(up, down);
    }

    #[test]
    fn range_between_orders_by_column_on_the_same_row() {
        assert_eq!(
            range_between(CellPoint::new(9, 3), CellPoint::new(2, 3)),
            range(2, 3, 9, 3)
        );
    }

    // ---- boundaryAt

    const SCREEN: ScreenRect = ScreenRect {
        left: 100.0,
        top: 50.0,
        width: 800.0,
        height: 240.0,
    }; // 80x24 of 10x10 cells

    #[test]
    fn boundary_picks_the_nearest_gap_across_and_the_row_down() {
        assert_eq!(
            boundary_at(100.0 + 34.0, 50.0 + 25.0, SCREEN, 80, 24),
            CellPoint::new(3, 2)
        );
        assert_eq!(
            boundary_at(100.0 + 36.0, 50.0 + 25.0, SCREEN, 80, 24),
            CellPoint::new(4, 2)
        );
    }

    #[test]
    fn boundary_clamps_a_pointer_outside_the_screen_to_its_edges() {
        assert_eq!(boundary_at(0.0, 0.0, SCREEN, 80, 24), CellPoint::new(0, 0));
        assert_eq!(
            boundary_at(5000.0, 5000.0, SCREEN, 80, 24),
            CellPoint::new(80, 23)
        );
    }

    #[test]
    fn boundary_rounds_a_half_cell_up_like_js_and_survives_a_zero_sized_screen() {
        // Exactly half a cell: Math.round goes up.
        assert_eq!(
            boundary_at(100.0 + 35.0, 50.0, SCREEN, 80, 24),
            CellPoint::new(4, 0)
        );
        let zero = ScreenRect {
            left: 0.0,
            top: 0.0,
            width: 0.0,
            height: 0.0,
        };
        assert_eq!(boundary_at(5.0, 5.0, zero, 80, 24).y, 23);
        assert_eq!(boundary_at(0.0, 0.0, zero, 0, 0), CellPoint::new(0, 0));
    }

    // ---- rowsToText

    /// Rows kept as they scrolled past, keyed by where they are now.
    fn kept(buf: Vec<(Vec<CellView>, bool)>, first_y: i64) -> HashMap<i64, RowSnapshot> {
        let n = buf.len();
        let b = fake(buf);
        (0..n)
            .map(|i| (first_y + i as i64, snapshot_row(&b, i, COLS)))
            .collect()
    }

    #[test]
    fn rows_to_text_copies_rows_that_have_scrolled_off_the_screen() {
        let map = kept(vec![row("one"), row("two"), row("three"), row("four")], -2);
        assert_eq!(
            rows_to_text(|y| map.get(&y), COLS, Some(rows(-2, 1)), "\n"),
            "one\ntwo\nthree\nfour"
        );
    }

    #[test]
    fn rows_to_text_keeps_partial_first_and_last_rows_and_joins_wrapped_rows() {
        let map = kept(vec![row("abcdef"), wrapped_row("gh"), row("ijk")], -1);
        assert_eq!(
            rows_to_text(|y| map.get(&y), COLS, r(2, -1, 2, 1), "\n"),
            "cdefgh\nij"
        );
    }

    #[test]
    fn rows_to_text_reads_a_row_it_never_saw_as_blank() {
        let map = kept(vec![row("top")], -3);
        assert_eq!(
            rows_to_text(|y| map.get(&y), COLS, Some(rows(-3, -2)), "\n"),
            "top\n"
        );
    }

    // ---- new: snapshots

    #[test]
    fn snapshot_row_records_wrap_fill_and_joined_cells() {
        let buf = fake(vec![row("abcde"), cells_row(vec![w("你", 2), w("", 0)])]);
        let s = snapshot_row(&buf, 0, COLS);
        assert!(s.filled && !s.wrapped);
        // Read as joining: the padding cell before the wrapped wide glyph is gone.
        assert_eq!(s.cells.text, "abcde");
        let buf = fake(vec![row("ab"), wrapped_row("cd")]);
        assert!(snapshot_row(&buf, 1, COLS).wrapped);
        assert!(!snapshot_row(&buf, 0, COLS).filled);
    }
}
