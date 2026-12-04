//! The pane's read-only history archive: rows older than the Snapshot's
//! history, which arrive as history chunks and sit directly above the model's
//! own scrollback.
//!
//! **Where rows come from.** A Snapshot carries the screen and as much of the
//! history window as fits the server's cell budget; the stream fetches the rest
//! of the window by itself, and asks for older rows when the pane sends
//! `Out::FetchOlder` (the view reached the top, or a search stepped past it).
//! The stream alone tracks what is asked for and in flight, and drops chunks
//! from a stale history epoch; the archive is a plain row store. Every chunk is parsed once, by a scratch alacritty `Term` at the chunk's
//! width, into styled rows with their wrap flags; the model's own parser never
//! sees archive rows, so the live model is never replayed for them.
//!
//! **Row numbers.** Chunks name absolute server history rows (0 is the first row
//! that ever scrolled into the pane's history). The archive keeps the absolute
//! row of its first row, and only takes a chunk that ends exactly there (a
//! resize renumbers history and a cleared history drops it, so both clear the
//! archive; the next Snapshot numbers it again).
//!
//! **The cap.** The window plus [`ARCHIVE_ROWS_BEYOND_WINDOW`] rows; a chunk that
//! would go past it keeps the rows nearest the archive, and the archive is full
//! (the pane asks for nothing more).

use std::collections::VecDeque;

use alacritty_terminal::grid::{Dimensions, Row};
use alacritty_terminal::index::{Column, Line};
use alacritty_terminal::term::cell::Cell;
use alacritty_terminal::vte::ansi::Processor;
use keitora_stream::{HistoryChunk, HISTORY_ROWS_MAX};

use crate::model::headless_term;

/// The history window when nothing is configured: the screen plus this many
/// recent rows arrive with a Snapshot (as chunks when they do not fit it).
pub const SNAPSHOT_HISTORY_ROWS_DEFAULT: u16 = 500;

/// The setting's name, as the state file stores it.
pub const SNAPSHOT_HISTORY_ROWS_KEY: &str = "terminal.snapshot_history_rows";

/// Rows the archive keeps beyond the window, fetched as the user scrolls up.
pub const ARCHIVE_ROWS_BEYOND_WINDOW: usize = 10_000;

/// The history window from a stored setting: a number, clamped to
/// `0..=10_000`; the default when nothing usable is stored.
pub fn snapshot_history_rows_from_stored(value: Option<&serde_json::Value>) -> u16 {
    let Some(v) = value else {
        return SNAPSHOT_HISTORY_ROWS_DEFAULT;
    };
    let clamp = |n: f64| n.clamp(0.0, f64::from(HISTORY_ROWS_MAX)) as u16;
    if let Some(n) = v.as_u64() {
        return clamp(n.min(u64::from(u32::MAX)) as f64);
    }
    match v.as_f64() {
        Some(n) if n.is_finite() => clamp(n.trunc()),
        _ => SNAPSHOT_HISTORY_ROWS_DEFAULT,
    }
}

/// Older history rows above the model's own, numbered by absolute server row.
#[derive(Debug, Default)]
pub struct HistoryArchive {
    /// The absolute server row of `rows[0]` (the next chunk ends here).
    /// `None` until a Snapshot names it, and again after a clear.
    first_row: Option<u64>,
    /// Oldest first.
    rows: VecDeque<Row<Cell>>,
    /// The most rows kept.
    cap: usize,
    /// The cap was reached: older rows are not wanted.
    full: bool,
    /// Bumped by every reset and clear: rows held under one generation keep
    /// their content and order (only a prepend adds to them), so a reader may
    /// keep what it read from them.
    generation: u64,
}

impl HistoryArchive {
    /// How many rows it holds.
    pub fn len(&self) -> usize {
        self.rows.len()
    }

    pub fn is_empty(&self) -> bool {
        self.rows.is_empty()
    }

    /// Row `i` (oldest first).
    pub fn row(&self, i: usize) -> Option<&Row<Cell>> {
        self.rows.get(i)
    }

    /// The absolute server row of the first row held, once known.
    pub fn first_row(&self) -> Option<u64> {
        self.first_row
    }

    /// Whether the cap was reached, so older rows would not be kept.
    pub fn is_full(&self) -> bool {
        self.full
    }

    /// Changes with every reset and clear (see the field).
    pub fn generation(&self) -> u64 {
        self.generation
    }

    /// A Snapshot arrived: empty, numbered from its first history row
    /// `first_row`, keeping at most the `window` plus the rows beyond it.
    pub fn reset(&mut self, first_row: u64, window: u16) {
        self.rows.clear();
        self.first_row = Some(first_row);
        self.cap = usize::from(window) + ARCHIVE_ROWS_BEYOND_WINDOW;
        self.full = false;
        self.generation += 1;
    }

    /// The server's history was renumbered (a resize) or cleared (`ESC[3J`):
    /// everything held is dropped, and nothing is taken until the next
    /// Snapshot numbers it again.
    pub fn clear(&mut self) {
        self.rows.clear();
        self.first_row = None;
        self.generation += 1;
    }

    /// Put `chunk` above what is held, parsed at `cols`; the rows added (0 when
    /// it does not end where the archive starts, or is empty).
    pub fn prepend(&mut self, chunk: &HistoryChunk, cols: usize) -> usize {
        if self.first_row != Some(chunk.before_row) {
            return 0;
        }
        let count = usize::from(chunk.rows).min(
            usize::try_from(chunk.before_row.saturating_sub(chunk.first_row)).unwrap_or(usize::MAX),
        );
        if count == 0 {
            return 0;
        }
        let room = self.cap.saturating_sub(self.rows.len());
        let keep = count.min(room);
        if keep < count {
            self.full = true;
        }
        if keep == 0 {
            return 0;
        }
        for row in parse_rows(&chunk.ansi, cols, count, count - keep)
            .into_iter()
            .rev()
        {
            self.rows.push_front(row);
        }
        self.first_row = Some(chunk.before_row - keep as u64);
        keep
    }
}

/// Rows `skip..count` of what the chunk's ANSI paints at `cols`, with their
/// wrap flags (a row that soft-wraps keeps alacritty's mark on its last cell).
/// Each row is moved out of the scratch grid and stored without its trailing
/// default cells: readers take a short row's missing cells as blanks.
fn parse_rows(ansi: &[u8], cols: usize, count: usize, skip: usize) -> Vec<Row<Cell>> {
    let lines = count.max(1);
    let mut term = headless_term(cols, lines, lines + 1);
    let mut parser: Processor = Processor::new();
    parser.advance(&mut term, ansi);
    let grid = term.grid_mut();
    let top = grid.history_size() as i32;
    let blank = Cell::default();
    (skip..count)
        .map(|i| {
            let mut row = std::mem::replace(
                &mut grid[Line(i as i32 - top)],
                Row::from_vec(Vec::new(), 0),
            );
            let used = (0..row.len())
                .rposition(|c| row[Column(c)] != blank)
                .map_or(0, |c| c + 1);
            let mut cells = row.front_split_off(used);
            cells.shrink_to_fit();
            Row::from_vec(cells, used)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use alacritty_terminal::term::cell::Flags;

    /// Rows `first..before` as the server sends them, one `row N` per line.
    fn chunk(before: u64, first: u64) -> HistoryChunk {
        HistoryChunk {
            before_row: before,
            first_row: first,
            oldest_row: 0,
            history_epoch: 3,
            rows: (before - first) as u16,
            ansi: (first..before)
                .flat_map(|r| format!("row {r}\r\n").into_bytes())
                .collect(),
        }
    }

    fn text(row: &Row<Cell>) -> String {
        let s: String = (0..row.len()).map(|c| row[Column(c)].c).collect();
        s.trim_end().to_string()
    }

    fn texts(a: &HistoryArchive) -> Vec<String> {
        (0..a.len()).map(|i| text(a.row(i).unwrap())).collect()
    }

    // Chunks go above the first row held, which moves up with each one.
    #[test]
    fn chunks_go_above_the_first_row() {
        let mut a = HistoryArchive::default();
        a.reset(100, 40);
        assert_eq!(a.first_row(), Some(100));
        assert_eq!(a.prepend(&chunk(100, 80), 10), 20);
        assert_eq!(a.len(), 20);
        assert_eq!(a.first_row(), Some(80));
        assert_eq!(texts(&a)[0], "row 80");
        assert_eq!(texts(&a)[19], "row 99");
        assert_eq!(a.prepend(&chunk(80, 70), 10), 10);
        assert_eq!(texts(&a)[0], "row 70");
        assert_eq!(a.first_row(), Some(70));
    }

    // A chunk that does not end where the archive starts adds nothing, and
    // after a clear nothing is taken until a Snapshot numbers the rows again.
    #[test]
    fn detached_chunks_and_chunks_after_a_clear_are_dropped() {
        let mut a = HistoryArchive::default();
        a.reset(100, 40);
        assert_eq!(a.prepend(&chunk(90, 80), 10), 0, "not adjacent");
        assert!(a.is_empty());
        assert_eq!(a.prepend(&chunk(100, 90), 10), 10);
        a.clear();
        assert!(a.is_empty());
        assert_eq!(a.first_row(), None);
        assert_eq!(a.prepend(&chunk(90, 80), 10), 0, "nowhere to put it");
        a.reset(10, 0);
        assert_eq!(a.prepend(&chunk(10, 5), 10), 5);
    }

    // Past the cap only the rows nearest the archive are kept, and the archive
    // is full.
    #[test]
    fn the_cap_keeps_the_newest_rows_and_fills_up() {
        let mut a = HistoryArchive::default();
        a.reset(20_000, 0);
        while !a.is_full() {
            let before = a.first_row().unwrap();
            a.prepend(&chunk(before, before - 500), 10);
        }
        assert_eq!(a.len(), ARCHIVE_ROWS_BEYOND_WINDOW);
        assert_eq!(texts(&a).last().unwrap(), "row 19999");
        a.reset(20_000, 0);
        assert!(!a.is_full() && a.is_empty(), "a Snapshot starts it over");
    }

    // A soft wrap inside a chunk keeps alacritty's mark on the row's last cell.
    #[test]
    fn a_chunk_keeps_its_soft_wraps() {
        let mut a = HistoryArchive::default();
        a.reset(4, 4);
        let c = HistoryChunk {
            before_row: 4,
            first_row: 1,
            oldest_row: 0,
            history_epoch: 3,
            rows: 3,
            ansi: b"abcdefghijklm\r\nnext\r\n".to_vec(),
        };
        assert_eq!(a.prepend(&c, 10), 3);
        assert_eq!(texts(&a), ["abcdefghij", "klm", "next"]);
        let wraps = |i: usize| {
            a.row(i)
                .unwrap()
                .last()
                .is_some_and(|c| c.flags.contains(Flags::WRAPLINE))
        };
        assert!(wraps(0) && !wraps(1) && !wraps(2));
    }

    // Rows are kept without their trailing default cells (a wrapped row keeps
    // its last cell, which carries the wrap); a reset or clear starts a new
    // generation, a prepend does not.
    #[test]
    fn rows_drop_their_trailing_blanks_and_resets_bump_the_generation() {
        let mut a = HistoryArchive::default();
        a.reset(100, 40);
        let g = a.generation();
        a.prepend(&chunk(100, 98), 10);
        assert_eq!(a.generation(), g);
        assert_eq!(a.row(0).unwrap().len(), "row 98".len());
        a.clear();
        assert!(a.generation() > g);
        let g = a.generation();
        a.reset(4, 4);
        assert!(a.generation() > g);
        let c = HistoryChunk {
            before_row: 4,
            first_row: 2,
            oldest_row: 0,
            history_epoch: 3,
            rows: 2,
            ansi: b"abcdefghijklm\r\n".to_vec(),
        };
        a.prepend(&c, 10);
        assert_eq!(a.row(0).unwrap().len(), 10, "the wrapped row is whole");
        assert_eq!(a.row(1).unwrap().len(), 3);
    }

    #[test]
    fn the_setting_is_clamped_and_defaults_when_unusable() {
        use serde_json::json;
        let read = |v: serde_json::Value| snapshot_history_rows_from_stored(Some(&v));
        assert_eq!(snapshot_history_rows_from_stored(None), 500);
        assert_eq!(read(json!(2000)), 2000);
        assert_eq!(read(json!(0)), 0);
        assert_eq!(read(json!(10_000)), 10_000);
        assert_eq!(read(json!(10_001)), 10_000);
        assert_eq!(read(json!(u64::MAX)), 10_000);
        assert_eq!(read(json!(-5)), 0);
        assert_eq!(read(json!(250.7)), 250);
        assert_eq!(read(json!("800")), 500);
        assert_eq!(read(json!(null)), 500);
    }
}
