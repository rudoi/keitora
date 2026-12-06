//! The selection model over screens painted by cursor moves (no row marked
//! wrapped) and, for scrolls, over a model's own history through its view.

use super::*;
use crate::model::TermModel;
use crate::rows::FixtureRows;
use crate::stream::Screen;

const COLS: usize = 20;
const ROWS: usize = 5;

/// `rows` painted onto a fresh screen by cursor moves (no clear: a clear
/// would push the blank screen into the model's history).
fn repaint(rows: &[&str]) -> Vec<u8> {
    let mut out = String::from("\x1b[0m\x1b[H");
    for (i, row) in rows.iter().enumerate() {
        out.push_str(&format!("\x1b[{};1H{row}", i + 1));
    }
    out.into_bytes()
}

fn screen(cols: usize, rows: &[&str], height: usize) -> TermModel {
    let mut m = TermModel::new(cols as u16, height as u16);
    m.feed(&repaint(rows));
    m
}

/// `line 1` … `line n`.
fn history(n: usize) -> Vec<String> {
    (1..=n).map(|i| format!("line {i}")).collect()
}

/// The `ROWS` lines on screen at `offset` rows above the live tail.
fn view(lines: &[String], offset: usize) -> TermModel {
    let end = lines.len() - offset;
    let start = end.saturating_sub(ROWS);
    let rows: Vec<&str> = lines[start..end].iter().map(String::as_str).collect();
    screen(COLS, &rows, ROWS)
}

fn at(x: usize, y: i64) -> Pointer {
    Pointer::at(x, y, COLS)
}

fn model() -> SelectionModel {
    SelectionModel::new(COLS, ROWS)
}

/// Press at `from` and drag to `to` in `mode`, then release.
fn select(
    m: &mut SelectionModel,
    buf: &dyn RowReader,
    mode: SelectionMode,
    from: Pointer,
    to: Pointer,
) {
    m.press(buf, from, mode);
    m.drag(buf, to);
    m.release();
}

fn copy(m: &SelectionModel, buf: &dyn RowReader) -> String {
    m.copy_text(buf, false).unwrap_or_default()
}

// ---- points

#[test]
fn a_pointer_reads_the_nearest_boundary_and_the_cell_under_it() {
    let screen = ScreenRect {
        left: 0.0,
        top: 0.0,
        width: 200.0,
        height: 50.0,
    }; // 20x5 cells of 10x10
    let p = pointer_at(36.0, 12.0, screen, COLS, ROWS);
    assert_eq!(p.boundary, CellPoint::new(4, 1));
    assert_eq!(p.cell, CellPoint::new(3, 1));
    let far = pointer_at(999.0, 999.0, screen, COLS, ROWS);
    assert_eq!(far.boundary, CellPoint::new(COLS, 4));
    assert_eq!(far.cell, CellPoint::new(COLS - 1, 4));
    assert_eq!(Pointer::at(COLS, 0, COLS).cell.x, COLS - 1);
}

// ---- character selection and copy

#[test]
fn a_drag_selects_by_cell_and_copies_with_the_platform_eol() {
    let buf = screen(COLS, &["hello world", "second line"], ROWS);
    let mut m = model();
    select(&mut m, &buf, SelectionMode::Char, at(0, 0), at(5, 1));
    assert!(m.has_selection());
    assert_eq!(m.range(), Some(SelectionRange::new(0, 0, 5, 1)));
    assert_eq!(copy(&m, &buf), "hello world\nsecon");
    assert_eq!(m.copy_text(&buf, true).unwrap(), "hello world\r\nsecon");
}

#[test]
fn a_backward_drag_orders_the_range() {
    let buf = screen(COLS, &["hello world"], ROWS);
    let mut m = model();
    select(&mut m, &buf, SelectionMode::Char, at(8, 0), at(2, 0));
    assert_eq!(m.range(), Some(SelectionRange::new(2, 0, 8, 0)));
    assert_eq!(copy(&m, &buf), "llo wo");
}

#[test]
fn a_click_without_a_drag_selects_nothing() {
    let buf = screen(COLS, &["hello"], ROWS);
    let mut m = model();
    select(&mut m, &buf, SelectionMode::Char, at(2, 0), at(2, 0));
    assert!(!m.has_selection());
    assert_eq!(m.range(), None);
    assert_eq!(m.copy_text(&buf, false), None);
}

#[test]
fn a_drag_extends_only_while_the_button_is_down() {
    let buf = screen(COLS, &["hello world"], ROWS);
    let mut m = model();
    select(&mut m, &buf, SelectionMode::Char, at(0, 0), at(5, 0));
    assert!(!m.dragging());
    m.drag(&buf, at(11, 0));
    assert_eq!(copy(&m, &buf), "hello");
}

#[test]
fn a_long_line_repainted_without_wrap_flags_is_rejoined_on_copy() {
    // herdr paints a 16-character line into a 10-column screen as two rows.
    let buf = screen(10, &["abcdefghij", "klmnop", "next"], 4);
    assert!(!buf.wrapped(1), "a repaint marks nothing wrapped");
    let mut m = SelectionModel::new(10, 4);
    select(
        &mut m,
        &buf,
        SelectionMode::Char,
        Pointer::at(0, 0, 10),
        Pointer::at(4, 2, 10),
    );
    assert_eq!(copy(&m, &buf), "abcdefghijklmnop\nnext");
}

#[test]
fn row_cells_give_the_painted_span_of_each_row() {
    let buf = screen(COLS, &["a", "b", "c"], ROWS);
    let mut m = model();
    select(&mut m, &buf, SelectionMode::Char, at(3, 0), at(2, 2));
    assert_eq!(m.row_cells(0), Some((3, COLS)));
    assert_eq!(m.row_cells(1), Some((0, COLS)));
    assert_eq!(m.row_cells(2), Some((0, 2)));
    assert_eq!(m.row_cells(3), None);
}

// ---- word selection

#[test]
fn a_double_click_selects_the_word_between_xterms_separators() {
    let buf = screen(COLS, &["foo(bar) baz, qux"], ROWS);
    let mut m = model();
    m.press(&buf, at(5, 0), SelectionMode::Word);
    m.release();
    assert_eq!(copy(&m, &buf), "bar");
    m.press(&buf, at(10, 0), SelectionMode::Word);
    m.release();
    assert_eq!(copy(&m, &buf), "baz");
}

#[test]
fn every_default_separator_ends_a_word_and_others_do_not() {
    let text = "a(b)c[d]e{f}g'h,i\"j`k l";
    let buf = screen(30, &[text], ROWS);
    let mut m = SelectionModel::new(30, ROWS);
    for (x, c) in text.chars().enumerate() {
        if WORD_SEPARATORS.contains(c) {
            continue;
        }
        m.press(&buf, Pointer::at(x, 0, 30), SelectionMode::Word);
        m.release();
        assert_eq!(copy(&m, &buf), c.to_string(), "at {x}");
    }
    // A path with dots, slashes, colons and dashes is one word.
    let buf = screen(COLS, &["open src/a-b.ts:12 x"], ROWS);
    m = model();
    m.press(&buf, at(8, 0), SelectionMode::Word);
    assert_eq!(copy(&m, &buf), "src/a-b.ts:12");
}

#[test]
fn a_double_click_on_a_separator_takes_its_neighbours_as_xterm_does() {
    let buf = screen(COLS, &["foo(bar) baz"], ROWS);
    let mut m = model();
    m.press(&buf, at(3, 0), SelectionMode::Word);
    assert_eq!(copy(&m, &buf), "foo(bar");
}

#[test]
fn a_double_click_on_blank_selects_nothing() {
    let buf = screen(COLS, &["foo   bar"], ROWS);
    let mut m = model();
    m.press(&buf, at(4, 0), SelectionMode::Word);
    m.release();
    assert!(!m.has_selection());
    m.press(&buf, at(4, 3), SelectionMode::Word);
    assert!(!m.has_selection(), "an empty row");
}

#[test]
fn a_word_with_wide_glyphs_is_whole_from_either_cell() {
    let buf = screen(COLS, &["你好 ok"], ROWS);
    let mut m = model();
    m.press(&buf, at(1, 0), SelectionMode::Word);
    assert_eq!(m.range(), Some(SelectionRange::new(0, 0, 4, 0)));
    assert_eq!(copy(&m, &buf), "你好");
}

#[test]
fn a_word_drag_extends_by_whole_words_either_way() {
    let buf = screen(COLS, &["foo bar baz"], ROWS);
    let mut m = model();
    select(&mut m, &buf, SelectionMode::Word, at(1, 0), at(9, 0));
    assert_eq!(copy(&m, &buf), "foo bar baz");
    select(&mut m, &buf, SelectionMode::Word, at(9, 0), at(5, 0));
    assert_eq!(copy(&m, &buf), "bar baz");
    // Dragged onto blank, the head is the point under the pointer.
    select(&mut m, &buf, SelectionMode::Word, at(5, 0), at(15, 0));
    assert_eq!(copy(&m, &buf), "bar baz");
}

// ---- line selection

#[test]
fn a_triple_click_selects_the_row_and_its_drag_whole_rows() {
    let buf = screen(COLS, &["first", "second line", "third"], ROWS);
    let mut m = model();
    m.press(&buf, at(3, 1), SelectionMode::Line);
    m.release();
    assert_eq!(m.range(), Some(SelectionRange::new(0, 1, COLS, 1)));
    assert_eq!(copy(&m, &buf), "second line");
    select(&mut m, &buf, SelectionMode::Line, at(3, 1), at(0, 2));
    assert_eq!(copy(&m, &buf), "second line\nthird");
}

#[test]
fn a_line_extends_over_rows_marked_wrapped() {
    // Fixture rows report every row after the first as wrapped.
    let buf = FixtureRows::from_text(&["abcd", "efgh"]);
    let mut m = SelectionModel::new(4, 2);
    m.press(&buf, Pointer::at(1, 1, 4), SelectionMode::Line);
    assert_eq!(m.range(), Some(SelectionRange::new(0, 0, 4, 1)));
    assert_eq!(m.copy_text(&buf, false).unwrap(), "abcdefgh");
}

// ---- rectangle selection

#[test]
fn a_rectangle_copies_its_raw_rows() {
    let buf = screen(6, &["abcdef", "ghijkl", "mnopqr"], 3);
    let mut m = SelectionModel::new(6, 3);
    select(
        &mut m,
        &buf,
        SelectionMode::Rect,
        Pointer::at(3, 2, 6),
        Pointer::at(1, 0, 6),
    );
    assert_eq!(m.range(), Some(SelectionRange::new(1, 0, 3, 2)));
    assert_eq!(m.copy_text(&buf, false).unwrap(), "bc\nhi\nno");
    assert_eq!(m.row_cells(1), Some((1, 3)));
    // Full-width rows are not rejoined, unlike a character selection.
    select(
        &mut m,
        &buf,
        SelectionMode::Rect,
        Pointer::at(0, 0, 6),
        Pointer::at(6, 1, 6),
    );
    assert_eq!(m.copy_text(&buf, true).unwrap(), "abcdef\r\nghijkl");
}

#[test]
fn a_rectangle_copies_plain_text_and_needs_width() {
    let rule = "─".repeat(12);
    let buf = screen(12, &[&rule, "❯ typed", &rule], 3);
    let mut m = SelectionModel::new(12, 3);
    select(
        &mut m,
        &buf,
        SelectionMode::Rect,
        Pointer::at(0, 0, 12),
        Pointer::at(12, 2, 12),
    );
    assert_eq!(
        m.copy_text(&buf, false).unwrap(),
        format!("{rule}\n❯ typed\n{rule}")
    );
    // A zero-width rectangle selects nothing.
    select(
        &mut m,
        &buf,
        SelectionMode::Rect,
        Pointer::at(2, 0, 12),
        Pointer::at(2, 2, 12),
    );
    assert!(!m.has_selection());
}

// ---- scrolls, output and history

/// `lines` printed as output (no newline after the last), so the screen shows
/// the last `ROWS` and the rest is the model's history.
fn term(lines: &[String]) -> TermModel {
    let mut t = TermModel::new(COLS as u16, ROWS as u16);
    t.feed(lines.join("\r\n").as_bytes());
    t
}

/// A selection over `t` with its view top where `t`'s is.
fn on(t: &TermModel) -> SelectionModel {
    let mut m = model();
    m.set_view_top(t.view_top());
    m
}

/// Scroll `t`'s view by `lines` (positive: into history) the way the pane
/// does, telling the selection where the view's top is now; how far it moved.
fn scroll(m: &mut SelectionModel, t: &mut TermModel, lines: i32) -> i64 {
    let moved = i64::from(t.scroll_display(lines));
    m.set_view_top(t.view_top());
    moved
}

// Points are absolute rows: the view's top row is whatever row it shows.
#[test]
fn points_are_absolute_rows_through_the_view_top() {
    let mut m = model();
    m.set_view_top(40);
    let p = m.point(CellPoint::new(3, 1));
    assert_eq!(p, SelPoint::new(41, 3));
    assert_eq!(m.cell(p), CellPoint::new(3, 1));
    // The view moved two rows into history: the same point is two rows lower.
    m.set_view_top(38);
    assert_eq!(m.cell(p), CellPoint::new(3, 3));
    assert_eq!(m.point(CellPoint::new(3, 3)), p);
    // x is clamped to the boundary past the last cell.
    assert_eq!(m.point(CellPoint::new(99, 0)).x, COLS);
}

#[test]
fn the_visible_row_spans_are_every_rows_painted_span_at_once() {
    let lines = history(30);
    let live = view(&lines, 0);
    let mut m = model();
    let by_row = |m: &SelectionModel| -> Vec<(usize, usize, usize)> {
        (0..ROWS)
            .filter_map(|y| m.row_cells(y).map(|(a, b)| (y, a, b)))
            .collect()
    };
    assert!(m.visible_row_spans().is_empty(), "nothing selected");
    select(&mut m, &live, SelectionMode::Char, at(3, 0), at(2, 2));
    assert_eq!(
        m.visible_row_spans(),
        vec![(0, 3, COLS), (1, 0, COLS), (2, 0, 2)]
    );
    assert_eq!(m.visible_row_spans(), by_row(&m));
    select(&mut m, &live, SelectionMode::Rect, at(1, 1), at(4, 3));
    assert_eq!(m.visible_row_spans(), vec![(1, 1, 4), (2, 1, 4), (3, 1, 4)]);
    // Partly scrolled off the top: only the rows still on screen.
    let mut t = term(&lines);
    let mut m = on(&t);
    scroll(&mut m, &mut t, 1);
    select(&mut m, &t, SelectionMode::Char, at(0, 0), at(5, 1));
    assert_eq!(scroll(&mut m, &mut t, -1), -1);
    assert_eq!(m.visible_row_spans(), vec![(0, 0, 5)]);
    assert_eq!(m.visible_row_spans(), by_row(&m));
    // And off the bottom.
    let mut t = term(&lines);
    let mut m = on(&t);
    select(&mut m, &t, SelectionMode::Char, at(0, 3), at(5, 4));
    assert_eq!(scroll(&mut m, &mut t, 1), 1);
    assert_eq!(m.visible_row_spans(), vec![(4, 0, COLS)]);
    assert_eq!(m.visible_row_spans(), by_row(&m));
}

#[test]
fn a_scroll_moves_the_selection_with_its_text() {
    let mut t = term(&history(30)); // lines 26..30 on screen
    let mut m = on(&t);
    select(&mut m, &t, SelectionMode::Char, at(0, 1), at(COLS, 1));
    assert_eq!(copy(&m, &t), "line 27");
    assert_eq!(scroll(&mut m, &mut t, 3), 3); // lines 23..27
    assert_eq!(m.range(), Some(SelectionRange::new(0, 4, COLS, 4)));
    assert_eq!(copy(&m, &t), "line 27");
    assert_eq!(m.row_cells(4), Some((0, COLS)));
    // Clamped at the top: it moves by what the view moved.
    assert_eq!(scroll(&mut m, &mut t, 100), 22);
    assert_eq!(m.range().unwrap().start.y, 26);
    assert_eq!(copy(&m, &t), "line 27");
}

// Output that scrolls the screen leaves the selection on its text: at the live
// tail the view's top moves down with the output, and the selection does not.
#[test]
fn output_scrolling_under_a_selection_keeps_it_on_its_text() {
    let mut t = term(&history(30));
    let mut m = on(&t);
    select(&mut m, &t, SelectionMode::Char, at(0, 1), at(COLS, 1));
    assert_eq!(copy(&m, &t), "line 27");
    t.feed(b"\r\nline 31\r\nline 32");
    m.set_view_top(t.view_top());
    assert!(m.has_selection(), "output never clears a selection");
    assert_eq!(copy(&m, &t), "line 27");
    assert_eq!(m.range(), Some(SelectionRange::new(0, -1, COLS, -1)));
    assert_eq!(m.visible_row_spans(), Vec::new(), "scrolled off the top");
    // Scrolled back, the view stays on its text as output arrives, and so
    // does the selection.
    scroll(&mut m, &mut t, 1);
    assert_eq!(m.row_cells(0), Some((0, COLS)));
    t.feed(b"\r\nline 33");
    m.set_view_top(t.view_top());
    assert_eq!(m.row_cells(0), Some((0, COLS)));
    assert_eq!(copy(&m, &t), "line 27");
}

#[test]
fn a_drag_extends_across_scrolls_and_copies_rows_off_screen() {
    let lines = history(30);
    let mut t = term(&lines); // lines 26..30
    let mut m = on(&t);
    // From the end of line 30 up to the top of the screen, button still down.
    m.press(&t, at(COLS, 4), SelectionMode::Char);
    m.drag(&t, at(0, 0));
    assert_eq!(copy(&m, &t), "line 26\nline 27\nline 28\nline 29\nline 30");
    // The wheel scrolls up three while the button is down.
    assert_eq!(scroll(&mut m, &mut t, 3), 3); // lines 23..27
    m.drag(&t, at(0, 0));
    m.release();
    let r = m.range().unwrap();
    assert_eq!(
        (r.start.y, r.end.y),
        (0, 7),
        "the anchor went below the screen"
    );
    let want: Vec<String> = (23..=30).map(|i| format!("line {i}")).collect();
    assert_eq!(copy(&m, &t), want.join("\n"));
    // Back down: the rows now above the screen are read from history.
    assert_eq!(scroll(&mut m, &mut t, -3), -3);
    assert_eq!(m.range().unwrap().start.y, -3);
    assert_eq!(copy(&m, &t), want.join("\n"));
    assert_eq!(m.visible_range(), Some(SelectionRange::new(0, 0, COLS, 4)));
}

// Rows put above everything (an older history chunk) move the selection down
// with its text.
#[test]
fn a_shift_moves_the_selection_down_with_its_text() {
    let buf = screen(COLS, &["a", "bb", "ccc"], ROWS);
    let mut m = model();
    select(&mut m, &buf, SelectionMode::Char, at(0, 1), at(2, 1));
    let (a, b) = m.points().unwrap();
    m.shift(7);
    assert_eq!(
        m.points(),
        Some((SelPoint::new(a.row + 7, 0), SelPoint::new(b.row + 7, 2)))
    );
    m.set_view_top(7);
    assert_eq!(m.row_cells(1), Some((0, 2)));
}

// A line selection and copy rejoin rows the model really marked wrapped,
// through its history as well as on the view.
#[test]
fn copy_rejoins_rows_wrapped_in_the_models_history() {
    // "line A" padded to 30 characters wraps once at 20 columns.
    let long = format!("{:<29}Z", "line A");
    let mut lines = vec![long.clone()];
    lines.extend(history(10));
    let mut t = term(&lines);
    assert!(t.wrapped(1), "the model marked the wrap");
    let mut m = on(&t);
    scroll(&mut m, &mut t, 100);
    assert_eq!(t.view_top(), 0);
    m.press(&t, at(3, 1), SelectionMode::Line);
    m.release();
    assert_eq!(m.range(), Some(SelectionRange::new(0, 0, COLS, 1)));
    assert_eq!(copy(&m, &t), long);
}

#[test]
fn typing_and_a_resize_clear_and_a_same_size_resize_does_not() {
    let buf = screen(COLS, &["hello"], ROWS);
    let mut m = model();
    select(&mut m, &buf, SelectionMode::Char, at(0, 0), at(3, 0));
    m.resize(COLS, ROWS);
    assert!(m.has_selection());
    m.typed();
    assert!(!m.has_selection());
    select(&mut m, &buf, SelectionMode::Char, at(0, 0), at(3, 0));
    m.resize(COLS + 1, ROWS);
    assert!(!m.has_selection());
    assert_eq!(m.size(), (COLS + 1, ROWS));
}

// ---- selecting cells directly (a search's highlight)

#[test]
fn selecting_cells_makes_a_character_selection_that_copies() {
    let buf = screen(COLS, &["hello world", "second line"], ROWS);
    let mut m = model();
    let pts = m.select_cells(1, 0, 6).expect("selected");
    assert_eq!(m.mode(), Some(SelectionMode::Char));
    assert!(!m.dragging());
    assert_eq!(m.range(), Some(SelectionRange::new(0, 1, 6, 1)));
    assert_eq!(m.points(), Some(pts));
    assert_eq!(copy(&m, &buf), "second");
    assert_eq!(m.row_cells(1), Some((0, 6)));
    // Past the last column it clamps; an empty span selects nothing.
    assert!(m.select_cells(0, 6, 99).is_some());
    assert_eq!(copy(&m, &buf), "world");
    assert_eq!(m.select_cells(0, 3, 3), None);
    assert!(!m.has_selection());
    assert_eq!(m.points(), None);
}

// A span may cross a wrap: it selects from its start row to its end row.
#[test]
fn a_span_selects_across_rows_and_follows_a_scroll() {
    let mut t = term(&history(30)); // lines 26..30
    let mut m = on(&t);
    let top = t.view_top() as i64;
    let pts = m
        .select_span(SelPoint::new(top + 1, 5), SelPoint::new(top + 2, 4))
        .unwrap();
    assert_eq!(copy(&m, &t), "27\nline");
    scroll(&mut m, &mut t, 3);
    // The same points, now three rows lower on the view.
    assert_eq!(m.points(), Some(pts));
    assert_eq!(m.row_cells(4), Some((5, COLS)));
    assert_eq!(m.row_cells(5), None, "off screen");
    // Backwards or empty, nothing.
    assert_eq!(
        m.select_span(SelPoint::new(top + 2, 0), SelPoint::new(top + 1, 0)),
        None
    );
}

#[test]
fn a_filter_gets_the_text_and_eol_and_a_rectangle_skips_it() {
    let buf = screen(COLS, &["abcd", "efgh"], ROWS);
    let mut m = model();
    select(&mut m, &buf, SelectionMode::Char, at(0, 0), at(4, 1));
    let shown = m
        .copy_text_with(&buf, true, |text, eol| format!("{}|{text}", eol.len()))
        .unwrap();
    assert_eq!(shown, "2|abcd\r\nefgh");
    select(&mut m, &buf, SelectionMode::Rect, at(0, 0), at(4, 1));
    let raw = m
        .copy_text_with(&buf, false, |_, _| "changed".to_string())
        .unwrap();
    assert_eq!(raw, "abcd\nefgh");
}
