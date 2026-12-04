//! Reading a row back as text, with a map from the text to cell columns, ported
//! from the earlier TypeScript `bufferText` over [`RowReader`].
//!
//! One adaptation: the TS map has an entry per UTF-16 unit; here it has one per
//! UTF-8 byte, so a Rust `regex` match's byte range maps straight to cells.

use crate::rows::{CellView, RowReader};

/// Whether `text` is only spaces (including the no-break spaces some TUIs paint).
pub fn is_blank(text: &str) -> bool {
    text.chars().all(|c| c == ' ' || c == '\u{a0}')
}

/// A row's text with the cell column of each UTF-8 byte, plus one entry for its end.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RowCells {
    pub text: String,
    pub cell_at: Vec<usize>,
}

fn cell_of(buf: &dyn RowReader, row: usize, col: usize) -> Option<CellView> {
    buf.cells(row).and_then(|cells| cells.into_iter().nth(col))
}

/// Whether the row after `row` starts with a wide glyph, so an empty last cell
/// of `row` is the padding left when a wide glyph wraps to the next row.
pub fn wraps_wide_glyph_after(buf: &dyn RowReader, row: usize) -> bool {
    cell_of(buf, row + 1, 0).is_some_and(|c| c.width == 2)
}

/// Box drawing and block elements: a row ending in one is a border, not wrapped text.
fn is_box_glyph(chars: &str) -> bool {
    chars
        .chars()
        .next()
        .is_some_and(|c| ('\u{2500}'..='\u{259f}').contains(&c))
}

/// Whether row `y` is filled to its last cell, so its text plausibly continues
/// on the next row. A wide glyph across the last two cells counts, as does an
/// empty last cell left by a wide glyph that wrapped. A trailing box-drawing
/// glyph does not.
pub fn is_filled(buf: &dyn RowReader, y: usize, cols: usize) -> bool {
    buf.cells(y)
        .is_some_and(|cells| is_filled_cells(buf, y, cols, &cells))
}

/// [`is_filled`] over row `y`'s `cells`, already read.
pub fn is_filled_cells(buf: &dyn RowReader, y: usize, cols: usize, cells: &[CellView]) -> bool {
    if cols < 1 {
        return false;
    }
    let last = cells.get(cols - 1);
    let mut chars = last.map(|c| c.chars.as_str()).unwrap_or_default();
    if last.is_some_and(|c| c.width == 0) {
        chars = cols
            .checked_sub(2)
            .and_then(|i| cells.get(i))
            .map(|c| c.chars.as_str())
            .unwrap_or_default();
    } else if chars.is_empty() {
        return wraps_wide_glyph_after(buf, y);
    }
    if chars.is_empty() || is_box_glyph(chars) {
        return false;
    }
    chars != " " && chars != "\u{a0}"
}

/// Walk the painted cells of `row`. A wide glyph's zero-width tail is skipped
/// and an empty cell reads as " ". With `joins_next` (the next row continues
/// this one), an empty last cell before a wrapped wide glyph is padding and is
/// skipped too. Fills `cell_at` when given.
fn read_row(
    buf: &dyn RowReader,
    row: usize,
    cols: usize,
    joins_next: bool,
    mut cell_at: Option<&mut Vec<usize>>,
) -> String {
    let mut text = String::new();
    if let Some(cells) = buf.cells(row) {
        for col in 0..cols {
            let Some(cell) = cells.get(col) else { continue };
            if cell.width == 0 {
                continue;
            }
            if cell.chars.is_empty()
                && joins_next
                && col == cols - 1
                && wraps_wide_glyph_after(buf, row)
            {
                continue;
            }
            let value = if cell.chars.is_empty() {
                " "
            } else {
                cell.chars.as_str()
            };
            text.push_str(value);
            if let Some(map) = cell_at.as_deref_mut() {
                map.extend(std::iter::repeat_n(col, value.len()));
            }
        }
    }
    if let Some(map) = cell_at {
        map.push(cols);
    }
    text
}

/// The text of row `row` (see [`read_row`] for how cells read).
pub fn buffer_row_text(buf: &dyn RowReader, row: usize, cols: usize, joins_next: bool) -> String {
    read_row(buf, row, cols, joins_next, None)
}

/// The text of row `row` with the map back to its cell columns.
pub fn buffer_row_cells(
    buf: &dyn RowReader,
    row: usize,
    cols: usize,
    joins_next: bool,
) -> RowCells {
    let mut cell_at = Vec::new();
    let text = read_row(buf, row, cols, joins_next, Some(&mut cell_at));
    RowCells { text, cell_at }
}

/// The cells a hit covers: its first cell column and its width in cells.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CellSpan {
    pub x: usize,
    pub width: usize,
}

/// The cells a hit at byte `col`, `len` bytes long, of a row's text covers.
pub fn cell_span(row: &RowCells, col: usize, len: usize) -> CellSpan {
    let last = row.cell_at.len().saturating_sub(1);
    let at = |i: usize| row.cell_at.get(i.min(last)).copied().unwrap_or_default();
    let x = at(col);
    let end = at(col + len);
    CellSpan {
        x,
        width: end.saturating_sub(x).max(1),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rows::FixtureRows;
    use keitora_stream::Screen;

    fn cell(chars: &str, width: u8) -> CellView {
        CellView::new(chars, width)
    }

    fn c(chars: &str) -> CellView {
        cell(chars, 1)
    }

    fn fake(rows: Vec<Vec<CellView>>) -> FixtureRows {
        FixtureRows::new(rows)
    }

    fn span(x: usize, width: usize) -> CellSpan {
        CellSpan { x, width }
    }

    #[test]
    fn maps_text_back_to_cell_columns_padding_empty_cells() {
        let buf = fake(vec![vec![c("a"), c(""), c("b")]]);
        let row = buffer_row_cells(&buf, 0, 3, false);
        assert_eq!(row.text, "a b");
        assert_eq!(buffer_row_text(&buf, 0, 3, false), "a b");
        assert_eq!(cell_span(&row, 2, 1), span(2, 1));
    }

    #[test]
    fn accounts_for_wide_glyphs() {
        // "你" takes cells 0-1 (cell 1 is its zero-width tail), then "ok".
        let buf = fake(vec![vec![cell("你", 2), cell("", 0), c("o"), c("k")]]);
        let row = buffer_row_cells(&buf, 0, 4, false);
        assert_eq!(row.text, "你ok");
        // Byte offsets: "你" is bytes 0..3, "o" is 3, "k" is 4.
        assert_eq!(cell_span(&row, 0, 3), span(0, 2));
        assert_eq!(cell_span(&row, 3, 2), span(2, 2));
        assert_eq!(cell_span(&row, 0, 5), span(0, 4));
    }

    #[test]
    fn handles_a_four_byte_glyph_in_one_cell() {
        let buf = fake(vec![vec![cell("😀", 2), cell("", 0), c("x")]]);
        let row = buffer_row_cells(&buf, 0, 3, false);
        assert_eq!(row.text, "😀x");
        assert_eq!(cell_span(&row, 4, 1), span(2, 1));
        assert_eq!(cell_span(&row, 0, 4), span(0, 2));
    }

    #[test]
    fn drops_the_padding_before_a_wrapped_wide_glyph_only_when_joined() {
        let buf = fake(vec![vec![c("a"), c("")], vec![cell("你", 2), cell("", 0)]]);
        assert_eq!(buffer_row_text(&buf, 0, 2, false), "a ");
        assert_eq!(
            buffer_row_cells(&buf, 0, 2, true),
            RowCells {
                text: "a".into(),
                cell_at: vec![0, 2]
            }
        );
    }

    #[test]
    fn reads_a_missing_row_as_empty() {
        assert_eq!(
            buffer_row_cells(&fake(vec![]), 0, 4, false),
            RowCells {
                text: String::new(),
                cell_at: vec![4]
            }
        );
    }

    #[test]
    fn wraps_wide_glyph_after_only_when_the_next_row_starts_with_one() {
        let buf = fake(vec![
            vec![c("a"), c("")],
            vec![cell("你", 2), cell("", 0)],
            vec![c("b"), c("")],
        ]);
        assert!(wraps_wide_glyph_after(&buf, 0));
        assert!(!wraps_wide_glyph_after(&buf, 1));
        // No next row.
        assert!(!wraps_wide_glyph_after(&buf, 2));
    }

    // ---- new: the fill heuristics and the grid reader (no TS tests of their own)

    #[test]
    fn is_blank_takes_spaces_and_no_break_spaces() {
        assert!(is_blank(""));
        assert!(is_blank(" \u{a0} "));
        assert!(!is_blank(" x "));
        assert!(!is_blank("\t"));
    }

    #[test]
    fn is_filled_follows_the_last_cell() {
        let buf = fake(vec![
            vec![c("a"), c("b")],
            vec![c("a"), c(" ")],
            vec![c("a"), c("\u{a0}")],
            vec![c("a"), c("\u{2502}")],
            vec![c("x"), cell("你", 2), cell("", 0)],
            vec![c("a"), c("")],
            vec![cell("你", 2), cell("", 0)],
        ]);
        assert!(is_filled(&buf, 0, 2));
        assert!(!is_filled(&buf, 1, 2), "a trailing space");
        assert!(!is_filled(&buf, 2, 2), "a trailing no-break space");
        assert!(!is_filled(&buf, 3, 2), "a box border");
        assert!(
            is_filled(&buf, 4, 3),
            "a wide glyph across the last two cells"
        );
        assert!(is_filled(&buf, 5, 2), "padding before a wrapped wide glyph");
        assert!(!is_filled(&buf, 9, 2), "a missing row");
        assert!(!is_filled(&buf, 0, 0), "no columns");
    }

    #[test]
    fn the_grid_reader_joins_a_wrapped_wide_glyph_like_xterm() {
        let mut m = crate::model::TermModel::new(3, 3);
        m.feed("ab你".as_bytes());
        assert!(is_filled(&m, 0, 3));
        assert_eq!(buffer_row_text(&m, 0, 3, false), "ab ");
        assert_eq!(buffer_row_text(&m, 0, 3, true), "ab");
        let row1 = buffer_row_cells(&m, 1, 3, false);
        assert_eq!(row1.text, "你 ");
        assert_eq!(cell_span(&row1, 0, 3), span(0, 2));
    }
}
