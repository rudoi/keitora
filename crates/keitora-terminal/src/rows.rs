//! Reading a terminal's rows the way the earlier TypeScript code read xterm's buffer.
//!
//! The TS helpers (`bufferText`, and later selection, links and search) walk an
//! xterm `IBuffer`: a row's cells, each with its characters and width, and
//! whether a row continues the one above. [`RowReader`] is that surface, with
//! an implementation over the alacritty grid ([`TermModel`]) and one over
//! fixtures that mirrors the TS tests' `fakeBuffer`.
//!
//! The model reads as the pane's rows: its archive, then the grid's history,
//! then the screen (what the pane's selection, search and copy work on);
//! [`Viewport`] reads only the rows the view shows at the display offset (what
//! links work on). Wrap flags are alacritty's own, set as
//! output wraps; text placed by cursor moves carries none, and the fill
//! heuristics in [`crate::buffer_text`] cover it, as in TS.

use alacritty_terminal::grid::{Dimensions, Row};
use alacritty_terminal::index::Column;
use alacritty_terminal::term::cell::{Cell, Flags};

use crate::buffer_text::RowCells;
use crate::model::TermModel;

/// One cell as xterm reports it: its characters (empty for a cell nothing was
/// written to, or the padding before a wide glyph that wrapped) and its width
/// (2 for a wide glyph, 0 for the wide glyph's tail, else 1).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CellView {
    pub chars: String,
    pub width: u8,
}

impl CellView {
    pub fn new(chars: &str, width: u8) -> Self {
        Self {
            chars: chars.to_string(),
            width,
        }
    }
}

/// A terminal's rows, top to bottom.
pub trait RowReader {
    /// How many rows there are.
    fn rows(&self) -> usize;
    /// Row `row`'s cells, left to right; `None` for a row out of range.
    fn cells(&self, row: usize) -> Option<Vec<CellView>>;
    /// Whether row `row` continues the row above it (xterm's `isWrapped`).
    fn wrapped(&self, row: usize) -> bool;
}

/// Fixture rows, as the TS tests' `fakeBuffer` builds them: every row after the
/// first reads as wrapped, unless [`FixtureRows::with_wraps`] says otherwise.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FixtureRows {
    rows: Vec<Vec<CellView>>,
    /// Each row's wrap mark; `None` marks every row after the first.
    wraps: Option<Vec<bool>>,
}

impl FixtureRows {
    pub fn new(rows: Vec<Vec<CellView>>) -> Self {
        Self { rows, wraps: None }
    }

    /// Rows with explicit wrap marks (a missing mark reads as unwrapped), as a
    /// herdr repaint has them: mostly none.
    pub fn with_wraps(rows: Vec<Vec<CellView>>, wraps: Vec<bool>) -> Self {
        Self {
            rows,
            wraps: Some(wraps),
        }
    }

    /// Rows of plain one-cell characters, one string per row.
    pub fn from_text(lines: &[&str]) -> Self {
        Self::new(
            lines
                .iter()
                .map(|l| {
                    l.chars()
                        .map(|c| CellView::new(&c.to_string(), 1))
                        .collect()
                })
                .collect(),
        )
    }
}

impl RowReader for FixtureRows {
    fn rows(&self) -> usize {
        self.rows.len()
    }

    fn cells(&self, row: usize) -> Option<Vec<CellView>> {
        self.rows.get(row).cloned()
    }

    fn wrapped(&self, row: usize) -> bool {
        match &self.wraps {
            Some(w) => row < self.rows.len() && w.get(row).copied().unwrap_or(false),
            None => row > 0 && row < self.rows.len(),
        }
    }
}

/// How one grid cell reads as text: the one rule both the cell list
/// ([`RowReader::cells`]) and the row text search reads are built from.
enum CellText<'a> {
    /// Past the end of a narrower (archived) row: a blank.
    Blank,
    /// A wide glyph's tail: no text, no width of its own.
    Tail,
    /// The empty last cell left when a wide glyph wrapped to the next row.
    Padding,
    /// A glyph (see [`push_glyph`]); `wide` for a double-width one.
    Glyph { cell: &'a Cell, wide: bool },
}

/// Cell `col` of `row`, read by [`CellText`]'s rule.
fn cell_text(row: &Row<Cell>, col: usize) -> CellText<'_> {
    if col >= row.len() {
        return CellText::Blank;
    }
    let cell = &row[Column(col)];
    let f = cell.flags;
    if f.contains(Flags::WIDE_CHAR_SPACER) {
        CellText::Tail
    } else if f.contains(Flags::LEADING_WIDE_CHAR_SPACER) {
        CellText::Padding
    } else {
        CellText::Glyph {
            cell,
            wide: f.contains(Flags::WIDE_CHAR),
        }
    }
}

/// A glyph's text: its character (a cell nothing was written to reads as a
/// space) and its combining marks.
fn push_glyph(cell: &Cell, out: &mut String) {
    out.push(if cell.c == '\0' { ' ' } else { cell.c });
    if let Some(extra) = cell.zerowidth() {
        out.extend(extra.iter());
    }
}

impl TermModel {
    /// The rows the view shows, at the display offset.
    pub fn viewport(&self) -> Viewport<'_> {
        Viewport { model: self }
    }

    /// `row`'s cells, as many as the grid is wide (a narrower archived row
    /// reads as blank past its end).
    fn row_cells(&self, row: &Row<Cell>) -> Vec<CellView> {
        (0..self.term().grid().columns())
            .map(|c| match cell_text(row, c) {
                CellText::Blank => CellView::new(" ", 1),
                CellText::Tail => CellView::new("", 0),
                CellText::Padding => CellView::new("", 1),
                CellText::Glyph { cell, wide } => {
                    let mut chars = String::new();
                    push_glyph(cell, &mut chars);
                    CellView {
                        chars,
                        width: if wide { 2 } else { 1 },
                    }
                }
            })
            .collect()
    }
}

impl TermModel {
    /// Absolute row `row`'s text (and, with `map`, the cell of each byte plus
    /// one for the end), exactly as [`crate::buffer_text::buffer_row_cells`]
    /// reads it through this reader, without building a cell list: a wide
    /// glyph's tail is skipped, an empty cell reads as " ", and with
    /// `joins_next` an empty last cell before a wrapped wide glyph is skipped.
    /// Empty for a row out of range. Search reads every row this way.
    pub(crate) fn row_text_cells(&self, row: usize, joins_next: bool, map: bool) -> RowCells {
        let mut out = RowCells::default();
        let cell_at = map.then_some(&mut out.cell_at);
        self.read_row_text(row, joins_next, &mut out.text, cell_at);
        out
    }

    /// [`Self::row_text_cells`]'s text, appended to `text` (search builds its
    /// lines this way, with no string per row).
    pub(crate) fn push_row_text(&self, row: usize, joins_next: bool, text: &mut String) {
        self.read_row_text(row, joins_next, text, None);
    }

    /// Append row `row`'s text to `text` and, when given, the cell of each of
    /// its bytes (counted from where it starts) plus one for its end to `cell_at`.
    fn read_row_text(
        &self,
        row: usize,
        joins_next: bool,
        text: &mut String,
        mut cell_at: Option<&mut Vec<usize>>,
    ) {
        let cols = self.term().grid().columns();
        if let Some(r) = self.row_at(row) {
            let next_starts_wide = || {
                self.row_at(row + 1)
                    .and_then(|n| (n.len() > 0).then(|| n[Column(0)].flags))
                    .is_some_and(|f| f.contains(Flags::WIDE_CHAR))
            };
            for col in 0..cols {
                let start = text.len();
                match cell_text(r, col) {
                    CellText::Tail => continue,
                    CellText::Padding if joins_next && col == cols - 1 && next_starts_wide() => {
                        continue
                    }
                    CellText::Blank | CellText::Padding => text.push(' '),
                    CellText::Glyph { cell, .. } => push_glyph(cell, text),
                }
                if let Some(map) = cell_at.as_deref_mut() {
                    map.extend(std::iter::repeat_n(col, text.len() - start));
                }
            }
        }
        if let Some(map) = cell_at {
            map.push(cols);
        }
    }
}

/// The pane's rows: the archive, then the Term's history, then its screen (one
/// absolute row space, [`TermModel::total_rows`]). A row continues the one
/// above it across the archive's seam as anywhere else.
impl RowReader for TermModel {
    fn rows(&self) -> usize {
        self.total_rows()
    }

    fn cells(&self, row: usize) -> Option<Vec<CellView>> {
        Some(self.row_cells(self.row_at(row)?))
    }

    fn wrapped(&self, row: usize) -> bool {
        self.row_wrapped(row)
    }
}

/// The model's rows as the view shows them: row `y` is view row `y` at the
/// display offset (row 0 the top of the view), so a reader row is a screen row.
/// Like a buffer of its own, its first row continues nothing.
#[derive(Clone, Copy)]
pub struct Viewport<'a> {
    model: &'a TermModel,
}

impl RowReader for Viewport<'_> {
    fn rows(&self) -> usize {
        self.model.term().grid().screen_lines()
    }

    fn cells(&self, row: usize) -> Option<Vec<CellView>> {
        Some(self.model.row_cells(self.model.view_row(row)?))
    }

    fn wrapped(&self, row: usize) -> bool {
        row > 0 && row < self.rows() && self.model.row_wrapped(self.model.view_top() + row)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use keitora_stream::Screen;

    fn model(cols: u16, rows: u16, bytes: &[u8]) -> TermModel {
        let mut m = TermModel::new(cols, rows);
        m.feed(bytes);
        m
    }

    fn texts(cells: &[CellView]) -> Vec<(&str, u8)> {
        cells.iter().map(|c| (c.chars.as_str(), c.width)).collect()
    }

    #[test]
    fn fixture_rows_wrap_every_row_after_the_first() {
        let f = FixtureRows::from_text(&["ab", "cd"]);
        assert_eq!(f.rows(), 2);
        assert!(!f.wrapped(0) && f.wrapped(1) && !f.wrapped(2));
        assert_eq!(texts(&f.cells(1).unwrap()), vec![("c", 1), ("d", 1)]);
        assert_eq!(f.cells(2), None);
        let w = FixtureRows::with_wraps(f.rows.clone(), vec![false, false]);
        assert!(!w.wrapped(1));
        let w = FixtureRows::with_wraps(f.rows.clone(), vec![true]);
        assert!(w.wrapped(0) && !w.wrapped(1) && !w.wrapped(5));
    }

    fn text(cells: Option<Vec<CellView>>) -> String {
        let s: String = cells.unwrap().iter().map(|c| c.chars.as_str()).collect();
        s.trim_end().to_string()
    }

    // The model reads as its whole grid, history first; the viewport reads
    // the screen rows the view shows, so the selection's row `y` is screen
    // row `y` wherever the view is.
    #[test]
    fn the_grid_reads_history_first_and_the_viewport_reads_the_rows_shown() {
        let mut out = Vec::new();
        for i in 0..50 {
            out.extend_from_slice(format!("line {i}\r\n").as_bytes());
        }
        let mut m = model(10, 4, &out);
        assert_eq!(m.rows(), 51, "47 rows of history and the screen");
        assert_eq!(m.term().grid().history_size(), 47);
        assert_eq!(text(m.cells(0)), "line 0");
        assert_eq!(text(m.cells(47)), "line 47");
        let v = m.viewport();
        assert_eq!(v.rows(), 4);
        assert_eq!(text(v.cells(0)), "line 47");
        assert_eq!(v.cells(4), None);
        m.scroll_display(10);
        let v = m.viewport();
        assert_eq!(text(v.cells(0)), "line 37");
        assert_eq!(text(v.cells(3)), "line 40");
        assert_eq!(m.row_text(0), "line 47", "row_text reads the live screen");
    }

    // A soft wrap is read the same through the grid and the viewport, but
    // the viewport's first row continues nothing.
    #[test]
    fn wraps_read_through_history_and_the_view_but_not_above_the_view() {
        // "abcdef" wraps over two 3-column rows, then 4 more lines.
        let m = model(3, 2, b"abcdef\r\nx\r\ny\r\nz\r\n");
        // Rows: abc, def, x, y, z, "" : history 4, screen 2.
        assert_eq!(m.term().grid().history_size(), 4);
        assert!(m.wrapped(1) && !m.wrapped(0) && !m.wrapped(2));
        let mut m = m;
        m.scroll_display(4);
        let v = m.viewport();
        assert_eq!(text(v.cells(0)), "abc");
        assert!(v.wrapped(1), "def continues abc");
        m.scroll_display(-1);
        let v = m.viewport();
        assert_eq!(text(v.cells(0)), "def");
        assert!(!v.wrapped(0), "the view's first row starts the view");
        assert!(!v.wrapped(9));
    }

    #[test]
    fn the_grid_reads_plain_cells_as_one_wide() {
        let m = model(4, 2, b"ab");
        assert_eq!(m.rows(), 2);
        assert_eq!(
            texts(&m.cells(0).unwrap()),
            vec![("a", 1), ("b", 1), (" ", 1), (" ", 1)]
        );
        assert_eq!(m.cells(2), None);
    }

    #[test]
    fn the_grid_reads_a_wide_glyph_and_its_tail() {
        let m = model(4, 1, "你o".as_bytes());
        assert_eq!(
            texts(&m.cells(0).unwrap()),
            vec![("你", 2), ("", 0), ("o", 1), (" ", 1)]
        );
    }

    #[test]
    fn the_grid_marks_a_soft_wrap_and_the_padding_before_a_wrapped_wide_glyph() {
        // "ab" then a wide glyph that cannot fit in the last cell of a 3-column row.
        let m = model(3, 3, "ab你".as_bytes());
        assert_eq!(
            texts(&m.cells(0).unwrap()),
            vec![("a", 1), ("b", 1), ("", 1)]
        );
        assert_eq!(texts(&m.cells(1).unwrap())[..2], [("你", 2), ("", 0)]);
        assert!(!m.wrapped(0));
        assert!(m.wrapped(1), "row 1 continues row 0");
        assert!(!m.wrapped(2));
        assert!(!m.wrapped(9));
        // An explicit newline is not a wrap.
        let n = model(3, 3, b"ab\r\ncd");
        assert!(!n.wrapped(1));
    }

    #[test]
    fn combining_marks_join_their_cell() {
        let m = model(4, 1, "e\u{301}x".as_bytes());
        let cells = m.cells(0).unwrap();
        assert_eq!(cells[0].chars, "e\u{301}");
        assert_eq!(cells[1].chars, "x");
    }

    // The text search reads row by row is exactly what buffer_row_cells reads
    // through the reader: wide glyphs, their tails, the padding before a wrapped
    // wide glyph, combining marks and blank rows alike.
    #[test]
    fn the_fast_row_text_matches_the_buffer_text_read() {
        let bytes = "ab你\r\ne\u{301}x 你好\r\n\r\nlast".as_bytes();
        let m = model(3, 4, bytes);
        for row in 0..m.rows() + 1 {
            for joins in [false, true] {
                let want = crate::buffer_text::buffer_row_cells(&m, row, 3, joins);
                assert_eq!(
                    m.row_text_cells(row, joins, true),
                    want,
                    "row {row} {joins}"
                );
                assert_eq!(m.row_text_cells(row, joins, false).text, want.text);
                let mut pushed = String::from(">");
                m.push_row_text(row, joins, &mut pushed);
                assert_eq!(pushed, format!(">{}", want.text));
            }
        }
    }

    // An archived row is stored without its trailing blanks; both readers
    // still read it at the grid's width, and agree on it.
    #[test]
    fn a_short_archived_row_reads_as_the_full_width_through_both_readers() {
        use keitora_stream::{HistoryChunk, Snapshot, SnapshotPayload, SnapshotReason};
        let mut m = TermModel::new(6, 2).with_history_window(10);
        let state = keitora_stream::StateRecord {
            cols: 6,
            rows: 2,
            cell_width_px: 0,
            cell_height_px: 0,
            alternate_screen: false,
            primary_omitted: false,
            cursor_x: 0,
            cursor_y: 1,
            cursor_visible: true,
            cursor_blinking: false,
            cursor_style: 0,
            modes: Vec::new(),
            kitty_keyboard_flags: 0,
            modify_other_keys: false,
            default_fg: None,
            default_bg: None,
            cursor_color: None,
            palette: Vec::new(),
            history_first_row: 3,
            oldest_row: 0,
            history_epoch: 0,
            history_rows_sent: 0,
            window_rows: 0,
        };
        m.reset(&Snapshot {
            offset: 0,
            reason: SnapshotReason::Subscribe,
            cols: 6,
            rows: 2,
            payload: SnapshotPayload::VtReplay {
                ansi: b"a\r\nb".to_vec(),
                state,
            },
        });
        m.history(&HistoryChunk {
            before_row: 3,
            first_row: 0,
            oldest_row: 0,
            history_epoch: 0,
            rows: 3,
            ansi: "x\r\n你\r\nabcdefgh\r\n".as_bytes().to_vec(),
        });
        assert_eq!(m.archive().len(), 3);
        assert!(m.archive().row(0).unwrap().len() < 6, "stored short");
        assert_eq!(
            texts(&m.cells(0).unwrap()),
            vec![("x", 1), (" ", 1), (" ", 1), (" ", 1), (" ", 1), (" ", 1)]
        );
        for row in 0..m.rows() {
            for joins in [false, true] {
                let want = crate::buffer_text::buffer_row_cells(&m, row, 6, joins);
                assert_eq!(
                    m.row_text_cells(row, joins, true),
                    want,
                    "row {row} {joins}"
                );
            }
        }
    }
}
