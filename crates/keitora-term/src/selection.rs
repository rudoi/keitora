//! The terminal pane's selection model: pure, over [`RowReader`].
//!
//! **Points.** A point is `(row, x)` with `row` an absolute row of the pane's
//! rows: the archive, then the model's history, then the screen (the
//! [`RowReader`] the model is given reads exactly that space, and the pane's
//! model is one). The pane tells the selection which absolute row the view's top
//! shows ([`SelectionModel::set_view_top`]); the pointer and the painted rows
//! are view rows, converted through it. So a selection stays on its text while
//! the view scrolls and while output scrolls, with nothing to account for.
//!
//! **What clears it.** A press, typing ([`SelectionModel::typed`]), a resize
//! ([`SelectionModel::resize`]), and the pane when the rows are renumbered (a
//! reset). Output never does. Rows put above the archive move every point down
//! by as many rows ([`SelectionModel::shift`]).
//!
//! **Modes.** Character (drag), word (double-click; xterm's default separators,
//! [`WORD_SEPARATORS`]), line (triple-click; extends over rows marked wrapped,
//! as xterm does) and rectangle (Alt+drag). Copy text rejoins wrapped rows,
//! right-trims and separates lines with CRLF on Windows; the caller can pass a
//! filter for the text ([`SelectionModel::copy_text_with`]). A rectangle copies
//! its raw rows.

use crate::rows::RowReader;
use crate::selection_text::{
    copy_eol, row_segment, rows_to_text, shift_selection, snapshot_row, CellPoint, ScreenRect,
    SelectionRange,
};

/// xterm's default word separators: a double-click word stops at these.
pub const WORD_SEPARATORS: &str = " ()[]{}',\"`";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SelectionMode {
    /// A plain drag, cell by cell.
    Char,
    /// A double-click: whole words.
    Word,
    /// A triple-click: whole lines.
    Line,
    /// An Alt+drag: a rectangle of cells.
    Rect,
}

/// A point on the pane's rows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct SelPoint {
    /// An absolute row: archive first, then the model's history, then the screen.
    pub row: i64,
    /// A cell boundary, `0..=cols`.
    pub x: usize,
}

impl SelPoint {
    pub const fn new(row: i64, x: usize) -> Self {
        Self { row, x }
    }

    /// Whether `self` comes before `other` in reading order (or is the same).
    fn before(self, other: SelPoint) -> bool {
        self.row < other.row || (self.row == other.row && self.x <= other.x)
    }
}

/// Where the pointer is, for the selection: the cell boundary nearest it (for
/// character and rectangle drags) and the cell under it (for words and lines).
/// Rows are view rows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Pointer {
    pub boundary: CellPoint,
    pub cell: CellPoint,
}

impl Pointer {
    /// A pointer exactly on a boundary, with the cell to its right (clamped).
    pub fn at(x: usize, y: i64, cols: usize) -> Self {
        Self {
            boundary: CellPoint::new(x, y),
            cell: CellPoint::new(x.min(cols.saturating_sub(1)), y),
        }
    }
}

/// The pointer at window pixel `(px, py)` over a `cols`×`rows` screen, both
/// clamped to it.
pub fn pointer_at(px: f32, py: f32, screen: ScreenRect, cols: usize, rows: usize) -> Pointer {
    let boundary = crate::selection_text::boundary_at(px, py, screen, cols, rows);
    let cell_w = screen.width / cols.max(1) as f32;
    let x = ((px - screen.left) / cell_w).floor();
    let max = cols.saturating_sub(1) as f32;
    let x = if x.is_nan() { 0.0 } else { x.clamp(0.0, max) };
    Pointer {
        boundary,
        cell: CellPoint::new(x as usize, boundary.y),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Span {
    start: SelPoint,
    end: SelPoint,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Sel {
    mode: SelectionMode,
    anchor: Span,
    head: Span,
}

/// The selection over one pane's rows.
#[derive(Debug, Clone)]
pub struct SelectionModel {
    cols: usize,
    rows: usize,
    /// The absolute row the view's top row shows.
    top: i64,
    sel: Option<Sel>,
    dragging: bool,
}

fn is_space(chars: &str) -> bool {
    chars.is_empty() || chars == " " || chars == "\u{a0}"
}

fn is_separator(chars: &str) -> bool {
    is_space(chars)
        || (chars.chars().count() == 1 && chars.chars().all(|c| WORD_SEPARATORS.contains(c)))
}

impl SelectionModel {
    pub fn new(cols: usize, rows: usize) -> Self {
        Self {
            cols: cols.max(1),
            rows: rows.max(1),
            top: 0,
            sel: None,
            dragging: false,
        }
    }

    pub fn size(&self) -> (usize, usize) {
        (self.cols, self.rows)
    }

    /// A new size: the selection's cells mean something else now, so it goes.
    pub fn resize(&mut self, cols: usize, rows: usize) {
        let (cols, rows) = (cols.max(1), rows.max(1));
        if (cols, rows) != (self.cols, self.rows) {
            self.cols = cols;
            self.rows = rows;
            self.clear();
        }
    }

    /// The view's top row shows absolute row `top` now (it scrolled, or output
    /// or history moved it). The selection stays on its rows.
    pub fn set_view_top(&mut self, top: usize) {
        self.top = top as i64;
    }

    /// `rows` rows went in above every row (older history): the selection
    /// moves down with its text.
    pub fn shift(&mut self, rows: usize) {
        let d = rows as i64;
        if let Some(sel) = self.sel.as_mut() {
            for span in [&mut sel.anchor, &mut sel.head] {
                span.start.row += d;
                span.end.row += d;
            }
        }
    }

    /// `rows` rows went from above every row (the oldest history, at the
    /// scrollback cap): the selection moves up with its text, and goes if any
    /// of its text went with them.
    pub fn shift_up(&mut self, rows: usize) {
        let d = rows as i64;
        let Some(sel) = self.sel.as_mut() else {
            return;
        };
        if [sel.anchor, sel.head]
            .iter()
            .any(|s| s.start.row.min(s.end.row) < d)
        {
            self.clear();
            return;
        }
        for span in [&mut sel.anchor, &mut sel.head] {
            span.start.row -= d;
            span.end.row -= d;
        }
    }

    // ---- points

    /// The point for view cell boundary `p`.
    pub fn point(&self, p: CellPoint) -> SelPoint {
        SelPoint {
            row: self.top + p.y,
            x: p.x.min(self.cols),
        }
    }

    /// Where `p` is on the view now (its row may be off screen).
    pub fn cell(&self, p: SelPoint) -> CellPoint {
        CellPoint::new(p.x, p.row - self.top)
    }

    // ---- spans for each mode

    fn char_span(&self, p: CellPoint) -> Span {
        let at = self.point(p);
        Span { start: at, end: at }
    }

    /// The word under view cell `cell` as cell boundaries on its row; `None` on
    /// blank.
    fn word_span(&self, buf: &dyn RowReader, cell: CellPoint) -> Option<Span> {
        let row = self.point(cell).row;
        let cells = buf.cells(usize::try_from(row).ok()?)?;
        let cols = self.cols.min(cells.len());
        if cols == 0 {
            return None;
        }
        let mut x = cell.x.min(cols - 1);
        if cells[x].width == 0 && x > 0 {
            x -= 1;
        }
        if is_space(&cells[x].chars) {
            return None;
        }
        let width = |i: usize| usize::from(cells[i].width).max(1);
        let mut start = x;
        while start > 0 {
            let mut prev = start - 1;
            if cells[prev].width == 0 && prev > 0 {
                prev -= 1;
            }
            if is_separator(&cells[prev].chars) {
                break;
            }
            start = prev;
        }
        let mut end = x + width(x);
        while end < cols && !is_separator(&cells[end].chars) {
            end += width(end);
        }
        let end = end.min(self.cols);
        Some(Span {
            start: SelPoint::new(row, start),
            end: SelPoint::new(row, end),
        })
    }

    /// The whole line under view cell `cell`, over the rows marked wrapped
    /// around it (off the view too).
    fn line_span(&self, buf: &dyn RowReader, cell: CellPoint) -> Span {
        let row = self.point(cell).row;
        let mut top = row;
        let mut bottom = row;
        let wrapped = |y: i64| usize::try_from(y).is_ok_and(|y| buf.wrapped(y));
        while top > 0 && wrapped(top) {
            top -= 1;
        }
        while bottom + 1 < buf.rows() as i64 && wrapped(bottom + 1) {
            bottom += 1;
        }
        Span {
            start: SelPoint::new(top, 0),
            end: SelPoint::new(bottom, self.cols),
        }
    }

    fn span(&self, buf: &dyn RowReader, mode: SelectionMode, at: Pointer) -> Option<Span> {
        match mode {
            SelectionMode::Char | SelectionMode::Rect => Some(self.char_span(at.boundary)),
            SelectionMode::Word => self.word_span(buf, at.cell),
            SelectionMode::Line => Some(self.line_span(buf, at.cell)),
        }
    }

    // ---- the pointer

    /// A press starts a selection in `mode` (a double-click word on blank
    /// starts none).
    pub fn press(&mut self, buf: &dyn RowReader, at: Pointer, mode: SelectionMode) {
        self.clear();
        self.sel = self.span(buf, mode, at).map(|span| Sel {
            mode,
            anchor: span,
            head: span,
        });
        self.dragging = self.sel.is_some();
    }

    /// The pointer moved during a drag: the head follows it, by cell, word or
    /// line. The anchor stays on its text.
    pub fn drag(&mut self, buf: &dyn RowReader, at: Pointer) {
        if !self.dragging {
            return;
        }
        let Some(sel) = self.sel else { return };
        let head = match sel.mode {
            // On blank the word head is just the point under the pointer.
            SelectionMode::Word => self
                .word_span(buf, at.cell)
                .unwrap_or_else(|| self.char_span(at.boundary)),
            mode => match self.span(buf, mode, at) {
                Some(s) => s,
                None => return,
            },
        };
        if let Some(sel) = self.sel.as_mut() {
            sel.head = head;
        }
    }

    /// The button came up. A click that selected nothing clears.
    pub fn release(&mut self) {
        self.dragging = false;
        if !self.has_selection() {
            self.clear();
        }
    }

    pub fn dragging(&self) -> bool {
        self.dragging
    }

    pub fn mode(&self) -> Option<SelectionMode> {
        self.sel.map(|s| s.mode)
    }

    /// Drop the selection.
    pub fn clear(&mut self) {
        self.sel = None;
        self.dragging = false;
    }

    /// Typing clears the selection, as in xterm.
    pub fn typed(&mut self) {
        self.clear();
    }

    /// Select from `start` to `end` (absolute points, `end.x` exclusive) as a
    /// character selection (xterm's `select`; a search highlights its hit this
    /// way, across a wrap too). It stays on its text, as a drag's does.
    /// Returns its two points, so the caller can tell later whether it is still
    /// the selection.
    pub fn select_span(&mut self, start: SelPoint, end: SelPoint) -> Option<(SelPoint, SelPoint)> {
        self.clear();
        let clamp = |p: SelPoint| SelPoint::new(p.row, p.x.min(self.cols));
        let (start, end) = (clamp(start), clamp(end));
        if start.row < 0 || end.before(start) || start == end {
            return None;
        }
        let span = Span { start, end };
        self.sel = Some(Sel {
            mode: SelectionMode::Char,
            anchor: span,
            head: span,
        });
        self.points()
    }

    /// Select cells `[from, to)` of absolute row `row` (see [`Self::select_span`]).
    pub fn select_cells(
        &mut self,
        row: usize,
        from: usize,
        to: usize,
    ) -> Option<(SelPoint, SelPoint)> {
        let row = row as i64;
        self.select_span(SelPoint::new(row, from), SelPoint::new(row, to))
    }

    /// The selection's two corners as points, ordered (`None` with nothing
    /// selected).
    pub fn points(&self) -> Option<(SelPoint, SelPoint)> {
        if !self.has_selection() {
            return None;
        }
        self.bounds()
    }

    // ---- the range

    /// The selection's two corners as points, ordered.
    fn bounds(&self) -> Option<(SelPoint, SelPoint)> {
        let s = self.sel?;
        if s.mode == SelectionMode::Rect {
            let (a, h) = (s.anchor.start, s.head.start);
            return Some((
                SelPoint::new(a.row.min(h.row), a.x.min(h.x)),
                SelPoint::new(a.row.max(h.row), a.x.max(h.x)),
            ));
        }
        let start = if s.anchor.start.before(s.head.start) {
            s.anchor.start
        } else {
            s.head.start
        };
        let end = if s.anchor.end.before(s.head.end) {
            s.head.end
        } else {
            s.anchor.end
        };
        Some((start, end))
    }

    /// The selection in absolute rows (the reader's rows).
    fn absolute_range(&self) -> Option<SelectionRange> {
        let (a, b) = self.bounds()?;
        Some(SelectionRange::new(a.x, a.row, b.x, b.row))
    }

    /// The selection in view coordinates, unclipped: rows may lie above or
    /// below the screen. For a rectangle, its top-left and bottom-right corners.
    pub fn range(&self) -> Option<SelectionRange> {
        let (a, b) = self.bounds()?;
        Some(SelectionRange {
            start: self.cell(a),
            end: self.cell(b),
        })
    }

    /// Whether anything is selected (a range of at least one cell).
    pub fn has_selection(&self) -> bool {
        let Some(r) = self.range() else { return false };
        if self.mode() == Some(SelectionMode::Rect) {
            r.start.x < r.end.x
        } else {
            r.start != r.end
        }
    }

    /// The part of the selection on screen, to paint; `None` when none is.
    pub fn visible_range(&self) -> Option<SelectionRange> {
        if !self.has_selection() {
            return None;
        }
        let r = self.range()?;
        if self.mode() == Some(SelectionMode::Rect) {
            let top = r.start.y.max(0);
            let bottom = r.end.y.min(self.rows as i64 - 1);
            return (top <= bottom).then(|| SelectionRange::new(r.start.x, top, r.end.x, bottom));
        }
        shift_selection(r, 0, self.rows, self.cols)
    }

    /// The selected cells of view row `y` as `[from, to)`, to paint.
    pub fn row_cells(&self, y: usize) -> Option<(usize, usize)> {
        let r = self.visible_range()?;
        self.cells_on(&r, y as i64)
    }

    /// The selected cells of every row on screen as `(row, from, to)`, for one
    /// paint: the range is worked out once, and nothing at all with nothing
    /// selected.
    pub fn visible_row_spans(&self) -> Vec<(usize, usize, usize)> {
        if self.sel.is_none() {
            return Vec::new();
        }
        let Some(r) = self.visible_range() else {
            return Vec::new();
        };
        (r.start.y..=r.end.y)
            .filter_map(|y| {
                let (from, to) = self.cells_on(&r, y)?;
                Some((usize::try_from(y).ok()?, from, to))
            })
            .collect()
    }

    /// The cells of row `y` inside the visible range `r`.
    fn cells_on(&self, r: &SelectionRange, y: i64) -> Option<(usize, usize)> {
        if y < r.start.y || y > r.end.y {
            return None;
        }
        if self.mode() == Some(SelectionMode::Rect) {
            return Some((r.start.x, r.end.x));
        }
        let from = if y == r.start.y { r.start.x } else { 0 };
        let to = if y == r.end.y { r.end.x } else { self.cols };
        (from < to).then_some((from, to))
    }

    // ---- copy

    /// The text to copy, read from `buf` (the pane's rows, absolute). Rejoined,
    /// right-trimmed and `eol`-separated (CRLF on Windows); a rectangle copies
    /// its raw rows. A row `buf` no longer has reads as blank.
    pub fn copy_text(&self, buf: &dyn RowReader, is_windows: bool) -> Option<String> {
        self.copy_text_with(buf, is_windows, |text, _| text)
    }

    /// [`SelectionModel::copy_text`] with the text passed through `filter`,
    /// along with the `eol` it used. A rectangle skips the filter.
    pub fn copy_text_with(
        &self,
        buf: &dyn RowReader,
        is_windows: bool,
        filter: impl FnOnce(String, &str) -> String,
    ) -> Option<String> {
        if !self.has_selection() {
            return None;
        }
        let range = self.absolute_range()?;
        let eol = copy_eol(is_windows);
        let cols = self.cols;
        let total = buf.rows() as i64;
        let row_at = |y: i64| {
            (0..total)
                .contains(&y)
                .then(|| snapshot_row(buf, y as usize, cols))
        };
        if self.mode() == Some(SelectionMode::Rect) {
            let lines: Vec<String> = (range.start.y..=range.end.y)
                .map(|y| {
                    row_at(y)
                        .map(|r| {
                            row_segment(&r.cells, range.start.x, range.end.x)
                                .trim_end_matches(' ')
                                .to_string()
                        })
                        .unwrap_or_default()
                })
                .collect();
            return Some(lines.join(eol));
        }
        let text = rows_to_text(row_at, cols, Some(range), eol);
        Some(filter(text, eol))
    }
}

#[cfg(test)]
mod tests;
