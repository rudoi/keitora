//! Find-in-history for a terminal pane, ported from the earlier TypeScript
//! `historySearch`.
//!
//! The pane owns its history, so search runs over its own rows (the archive,
//! the model's history, the screen: [`SearchLines::read`]), one string per
//! logical line: a row and the rows after it joined while they are marked
//! wrapped. Each line keeps where its rows start, so a hit maps back to exact
//! cells on exact rows ([`SearchLines::locate`]), across a wrap too, and is
//! reached by scrolling the pane's own view. A scroll offset counts rows above
//! the live tail: at offset `o` the screen shows rows `[total - rows - o, total - o)`.
//!
//! Offsets: a [`Match`]'s `col` and `len` are **UTF-8 bytes** of its line (the
//! TS has UTF-16 units); the rows' cell maps turn them into cells, so a wide
//! glyph counts as two cells there.
//!
//! Adaptations from the TS (whose regexes are JS `RegExp`): patterns run on the
//! `regex` crate, which has no lookaround or backreferences, so a query using
//! them reports [`SearchError::InvalidRegex`] instead of matching. Case-insensitive
//! search folds Unicode case (JS's non-`u` `i` flag folds less). `appOwnsScroll`
//! is `TermModel::app_owns_scroll`, which reads the two mode bits (alternate
//! screen, mouse reporting) off the model.

use regex::RegexBuilder;

use crate::buffer_text::{buffer_row_cells, cell_span, CellSpan, RowCells};
use crate::model::TermModel;
use crate::rows::RowReader;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SearchFlags {
    pub case_sensitive: bool,
    pub regex: bool,
}

/// One hit: `line` indexes the searched lines, `col`/`len` are bytes in it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Match {
    pub line: usize,
    pub col: usize,
    pub len: usize,
}

impl Match {
    pub const fn new(line: usize, col: usize, len: usize) -> Self {
        Self { line, col, len }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SearchError {
    InvalidRegex,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MatchResult {
    /// Every hit, in reading order (oldest line first, left to right).
    pub matches: Vec<Match>,
    /// How many lines were searched.
    pub line_count: usize,
    pub error: Option<SearchError>,
}

/// The cells a hit covers: from `start` to `end` (exclusive), each an
/// absolute row and a cell boundary on it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HitCells {
    pub start: (usize, usize),
    pub end: (usize, usize),
}

/// Where one logical line's rows are.
#[derive(Debug, Clone, PartialEq, Eq)]
struct LineRows {
    /// Its first absolute row.
    first: usize,
    /// Where each row's text starts in the line, in bytes.
    starts: Vec<usize>,
}

/// The pane's rows as logical lines, oldest first.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SearchLines {
    lines: Vec<String>,
    rows: Vec<LineRows>,
    cols: usize,
    /// The leading lines read wholly from the archive, which a later read of
    /// the same archive keeps.
    archive: Option<ArchiveLines>,
}

/// Which archive some leading lines were read from, and how many: every line
/// before the archive's last one (that one may continue past the seam).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct ArchiveLines {
    /// The archive's generation and length when read.
    key: (u64, usize),
    lines: usize,
}

/// What identifies the archive rows `model` shows: none on the alternate
/// screen or with an empty archive.
fn archive_key(model: &TermModel) -> Option<(u64, usize)> {
    let a = model.archive();
    (!model.alt_screen() && !a.is_empty()).then(|| (a.generation(), a.len()))
}

impl SearchLines {
    /// Every row of `model` (archive, history, screen) joined into logical
    /// lines: a row joins the line above while it is marked wrapped. A line is
    /// right-trimmed; blank rows stay lines of their own.
    pub fn read(model: &TermModel) -> Self {
        Self {
            cols: usize::from(model.size().0),
            ..Self::default()
        }
        .read_from(model, 0)
    }

    /// [`Self::read`] again after output: the lines read from the archive are
    /// kept while it holds the same rows at the same width (archive rows never
    /// change), so only the rest is read.
    pub fn reread(mut self, model: &TermModel) -> Self {
        let cols = usize::from(model.size().0);
        match self.archive {
            Some(a) if self.cols == cols && archive_key(model) == Some(a.key) => {
                let resume = self.rows[a.lines].first;
                self.lines.truncate(a.lines);
                self.rows.truncate(a.lines);
                self.archive = None;
                self.read_from(model, resume)
            }
            _ => Self::read(model),
        }
    }

    /// Read every row from `start` (the first row of a line) on, after the
    /// lines held.
    fn read_from(mut self, model: &TermModel, start: usize) -> Self {
        let total = model.total_rows();
        let mut line = String::new();
        let mut wrapped = false;
        for row in start..total {
            let next_wrapped = model.wrapped(row + 1);
            if !wrapped {
                if row > start {
                    self.lines.push(trimmed(std::mem::take(&mut line)));
                }
                self.rows.push(LineRows {
                    first: row,
                    starts: Vec::new(),
                });
            }
            if let Some(r) = self.rows.last_mut() {
                r.starts.push(line.len());
            }
            model.push_row_text(row, next_wrapped, &mut line);
            wrapped = next_wrapped;
        }
        if total > start {
            self.lines.push(trimmed(line));
        }
        self.archive = archive_key(model).map(|key| ArchiveLines {
            key,
            // The line the archive's last row is on, and every line after it,
            // are read again.
            lines: self.rows.partition_point(|r| r.first < key.1) - 1,
        });
        self
    }

    /// The lines, to search with [`find_in_lines`].
    pub fn lines(&self) -> &[String] {
        &self.lines
    }

    pub fn len(&self) -> usize {
        self.lines.len()
    }

    pub fn is_empty(&self) -> bool {
        self.lines.is_empty()
    }

    /// The absolute row of byte `col` of line `line`, and the byte in that row.
    fn row_of(&self, line: usize, col: usize) -> Option<(usize, usize)> {
        let r = self.rows.get(line)?;
        let k = r.starts.partition_point(|&s| s <= col).checked_sub(1)?;
        Some((r.first + k, col - r.starts[k]))
    }

    /// The cells hit `m` covers on `model`'s rows, read back now (`None` when
    /// they are gone). The model must be the one these lines were read from,
    /// with no output since.
    pub fn locate(&self, model: &TermModel, m: Match) -> Option<HitCells> {
        let (start_row, start_byte) = self.row_of(m.line, m.col)?;
        let last = m.col + m.len.max(1) - 1;
        let (end_row, end_byte) = self.row_of(m.line, last)?;
        let cells = |row: usize| model.row_text_cells(row, model.wrapped(row + 1), true);
        let start = cell_span(&cells(start_row), start_byte, 1);
        let end_cells = cells(end_row);
        let end = cell_span(&end_cells, end_byte, 1);
        Some(HitCells {
            start: (start_row, start.x),
            end: (end_row, (end.x + end.width).min(self.cols.max(1))),
        })
    }

    /// The absolute row line `line` starts on.
    pub fn first_row(&self, line: usize) -> Option<usize> {
        self.rows.get(line).map(|r| r.first)
    }
}

fn trimmed(mut s: String) -> String {
    s.truncate(s.trim_end_matches(' ').len());
    s
}

/// All non-overlapping hits of `query` in each line. Zero-length regex hits are
/// skipped.
pub fn find_in_lines<S: AsRef<str>>(lines: &[S], query: &str, flags: SearchFlags) -> MatchResult {
    let line_count = lines.len();
    if query.is_empty() {
        return MatchResult {
            line_count,
            ..Default::default()
        };
    }
    let pattern = if flags.regex {
        query.to_string()
    } else {
        regex::escape(query)
    };
    let Ok(re) = RegexBuilder::new(&pattern)
        .case_insensitive(!flags.case_sensitive)
        .build()
    else {
        return MatchResult {
            matches: Vec::new(),
            line_count,
            error: Some(SearchError::InvalidRegex),
        };
    };
    let matches = lines
        .iter()
        .enumerate()
        .flat_map(|(line, text)| {
            re.find_iter(text.as_ref())
                .filter(|m| !m.is_empty())
                .map(move |m| Match::new(line, m.start(), m.len()))
                .collect::<Vec<_>>()
        })
        .collect();
    MatchResult {
        matches,
        line_count,
        error: None,
    }
}

/// The scroll offset that puts row `match_line` in the middle of the screen,
/// clamped to the rows that exist. 0 (the live tail) when the row is already on
/// the live screen.
pub fn target_offset(match_line: usize, total_lines: usize, viewport_rows: usize) -> usize {
    let max_offset = total_lines.saturating_sub(viewport_rows);
    if match_line >= max_offset {
        return 0;
    }
    let centred = max_offset + viewport_rows / 2 - match_line;
    centred.min(max_offset)
}

/// Move `index` by `delta` through `count` hits, wrapping at both ends.
pub fn step_index(index: usize, count: usize, delta: i64) -> usize {
    if count == 0 {
        return 0;
    }
    (index as i64 + delta).rem_euclid(count as i64) as usize
}

/// Where the hit `old` (in a search over `old_total` lines) sits in a fresh
/// search over `new_total` lines. History grows from the live end (and older
/// rows arrive above it), so a hit is identified by its distance from the end:
/// the same line and column if it is still there, otherwise the nearest one.
/// `None` when there are no hits.
pub fn reanchor_index(
    old: Match,
    old_total: usize,
    fresh: &[Match],
    new_total: usize,
) -> Option<usize> {
    let from_end = old_total as i64 - old.line as i64;
    let mut best: Option<(usize, u128)> = None;
    for (i, m) in fresh.iter().enumerate() {
        let lines = (new_total as i64 - m.line as i64 - from_end).unsigned_abs() as u128;
        let dist = lines * 1_000_000 + m.col.abs_diff(old.col) as u128;
        if best.is_none_or(|(_, d)| dist < d) {
            best = Some((i, dist));
        }
    }
    best.map(|(i, _)| i)
}

/// The cells a hit covers on one row read back: `row` is [`buffer_row_cells`]
/// of the row, and the hit's bytes index that row's text.
pub fn match_cells(row: &RowCells, m: Match) -> CellSpan {
    cell_span(row, m.col, m.len)
}

/// [`match_cells`] for row `y` of `buf`, `cols` wide.
pub fn match_cells_on(buf: &dyn RowReader, y: usize, cols: usize, m: Match) -> CellSpan {
    match_cells(&buffer_row_cells(buf, y, cols, false), m)
}

#[cfg(test)]
mod tests {
    use super::*;
    use keitora_stream::Screen;

    const PLAIN: SearchFlags = SearchFlags {
        case_sensitive: false,
        regex: false,
    };

    /// Split text into lines (LF or CRLF; the piece after a final newline is
    /// not a line), then find.
    fn find(text: &str, query: &str, flags: SearchFlags) -> MatchResult {
        let mut lines: Vec<&str> = text
            .split('\n')
            .map(|l| l.strip_suffix('\r').unwrap_or(l))
            .collect();
        if lines.last().is_some_and(|l| l.is_empty()) {
            lines.pop();
        }
        find_in_lines(&lines, query, flags)
    }

    fn m(line: usize, col: usize, len: usize) -> Match {
        Match::new(line, col, len)
    }

    fn model(cols: u16, rows: u16, bytes: &[u8]) -> TermModel {
        let mut t = TermModel::new(cols, rows);
        t.feed(bytes);
        t
    }

    // ---- lines over the pane's rows

    // Rows marked wrapped join into one line; each row's start maps a hit back
    // to its row and cells, also on the row after a wrap and across it.
    #[test]
    fn wrapped_rows_join_into_one_line_and_a_hit_maps_back_to_cells() {
        // "abcdefghij" wraps at 4 columns into abcd / efgh / ij; then "next".
        let t = model(4, 6, b"abcdefghij\r\nnext");
        let lines = SearchLines::read(&t);
        assert_eq!(lines.lines()[..2], ["abcdefghij", "next"]);
        assert_eq!(lines.first_row(1), Some(3));
        let r = find_in_lines(lines.lines(), "fgh", PLAIN);
        assert_eq!(r.matches, [m(0, 5, 3)]);
        let hit = lines.locate(&t, r.matches[0]).unwrap();
        assert_eq!(
            hit,
            HitCells {
                start: (1, 1),
                end: (1, 4)
            }
        );
        // Across the wrap: "dEf" spans rows 0 and 1.
        let r = find_in_lines(lines.lines(), "def", PLAIN);
        let hit = lines.locate(&t, r.matches[0]).unwrap();
        assert_eq!(
            hit,
            HitCells {
                start: (0, 3),
                end: (1, 2)
            }
        );
        let r = find_in_lines(lines.lines(), "next", PLAIN);
        let hit = lines.locate(&t, r.matches[0]).unwrap();
        assert_eq!(
            hit,
            HitCells {
                start: (3, 0),
                end: (3, 4)
            }
        );
    }

    // Every row is a line or part of one, history first: blank rows count, so
    // a line's index follows the rows.
    #[test]
    fn lines_run_over_history_and_the_screen_with_blank_rows_kept() {
        let mut out = Vec::new();
        for i in 0..30 {
            out.extend_from_slice(format!("line {i}\r\n").as_bytes());
        }
        out.extend_from_slice(b"\r\nlast");
        let t = model(10, 5, &out);
        let lines = SearchLines::read(&t);
        assert_eq!(lines.len(), t.total_rows());
        assert_eq!(lines.lines()[0], "line 0");
        assert_eq!(lines.lines()[30], "");
        assert_eq!(lines.lines()[31], "last");
        let r = find_in_lines(lines.lines(), "line 7", PLAIN);
        let hit = lines.locate(&t, r.matches[0]).unwrap();
        assert_eq!(hit.start, (7, 0));
    }

    // Wide glyphs: a hit's bytes map to two cells per glyph.
    #[test]
    fn a_hit_after_wide_glyphs_maps_to_their_cells() {
        let t = model(12, 2, "你好 error".as_bytes());
        let lines = SearchLines::read(&t);
        let r = find_in_lines(lines.lines(), "error", PLAIN);
        assert_eq!(r.matches, [m(0, 7, 5)]);
        let hit = lines.locate(&t, r.matches[0]).unwrap();
        assert_eq!(
            hit,
            HitCells {
                start: (0, 5),
                end: (0, 10)
            }
        );
    }

    // ---- findInLines

    #[test]
    fn is_case_insensitive_by_default() {
        let r = find("Error here\nno\nerror ERROR", "error", PLAIN);
        assert_eq!(r.matches, [m(0, 0, 5), m(2, 0, 5), m(2, 6, 5)]);
        assert_eq!(r.line_count, 3);
        assert_eq!(r.error, None);
    }

    #[test]
    fn respects_case_sensitivity() {
        let flags = SearchFlags {
            case_sensitive: true,
            regex: false,
        };
        assert_eq!(find("Error error", "error", flags).matches, [m(0, 6, 5)]);
    }

    #[test]
    fn treats_regex_metacharacters_literally_when_regex_is_off() {
        assert_eq!(find("a.b axb (x)", "a.b", PLAIN).matches, [m(0, 0, 3)]);
        assert_eq!(find("f(x) [y]", "(x) [", PLAIN).matches, [m(0, 1, 5)]);
    }

    #[test]
    fn matches_regexes() {
        let flags = SearchFlags {
            case_sensitive: true,
            regex: true,
        };
        let r = find("id=12 id=345\nid=x", r"id=\d+", flags);
        assert_eq!(r.matches, [m(0, 0, 5), m(0, 6, 6)]);
    }

    #[test]
    fn finds_several_non_overlapping_hits_per_line() {
        assert_eq!(find("aaaa", "aa", PLAIN).matches, [m(0, 0, 2), m(0, 2, 2)]);
    }

    #[test]
    fn reports_an_invalid_regex_instead_of_throwing() {
        let flags = SearchFlags {
            case_sensitive: false,
            regex: true,
        };
        assert_eq!(
            find("abc", "a(", flags),
            MatchResult {
                matches: vec![],
                line_count: 1,
                error: Some(SearchError::InvalidRegex)
            }
        );
    }

    #[test]
    fn skips_zero_length_regex_hits_without_looping() {
        let flags = SearchFlags {
            case_sensitive: false,
            regex: true,
        };
        assert!(find("abc", "x*", flags).matches.is_empty());
        assert_eq!(find("ab", "^|b", flags).matches, [m(0, 1, 1)]);
    }

    #[test]
    fn finds_nothing_for_an_empty_query() {
        assert_eq!(
            find("abc\ndef", "", PLAIN),
            MatchResult {
                matches: vec![],
                line_count: 2,
                error: None
            }
        );
    }

    #[test]
    fn counts_trailing_blank_rows_in_the_line_count() {
        let r = find("x\n   \n\n", "x", PLAIN);
        assert_eq!(r.line_count, 3);
        assert_eq!(r.matches, [m(0, 0, 1)]);
    }

    #[test]
    fn searches_pre_split_lines() {
        assert_eq!(
            find_in_lines(&["foo", "bar foo"], "foo", PLAIN).matches,
            [m(0, 0, 3), m(1, 4, 3)]
        );
    }

    // ---- targetOffset (100 lines of history on a 20-row screen: the live screen is 80..99)

    /// The screen row `line` shows on at scroll `offset`, or `None` off screen.
    fn row_in_viewport(line: usize, total: usize, rows: usize, offset: usize) -> Option<usize> {
        let row = line as i64 - (total as i64 - rows as i64 - offset as i64);
        (0..rows as i64).contains(&row).then_some(row as usize)
    }

    #[test]
    fn target_is_0_for_a_line_on_the_live_screen() {
        assert_eq!(target_offset(99, 100, 20), 0);
        assert_eq!(target_offset(80, 100, 20), 0);
    }

    #[test]
    fn target_centres_a_mid_history_line() {
        let off = target_offset(50, 100, 20);
        assert_eq!(off, 40);
        assert_eq!(row_in_viewport(50, 100, 20, off), Some(10));
    }

    #[test]
    fn target_centres_a_line_just_above_the_live_screen() {
        let off = target_offset(79, 100, 20);
        assert_eq!(off, 11);
        assert_eq!(row_in_viewport(79, 100, 20, off), Some(10));
    }

    #[test]
    fn target_clamps_at_the_top_of_history() {
        assert_eq!(target_offset(0, 100, 20), 80);
        assert_eq!(target_offset(5, 100, 20), 80);
        assert_eq!(row_in_viewport(5, 100, 20, 80), Some(5));
    }

    #[test]
    fn target_is_0_when_history_is_shorter_than_the_screen() {
        assert_eq!(target_offset(0, 10, 20), 0);
        assert_eq!(target_offset(0, 20, 20), 0);
    }

    #[test]
    fn target_handles_an_odd_row_count() {
        let off = target_offset(30, 100, 21);
        assert_eq!(row_in_viewport(30, 100, 21, off), Some(10));
    }

    // ---- stepIndex

    #[test]
    fn step_wraps_both_ways() {
        assert_eq!(step_index(0, 3, -1), 2);
        assert_eq!(step_index(2, 3, 1), 0);
        assert_eq!(step_index(1, 3, -1), 0);
    }

    #[test]
    fn step_is_0_with_no_hits() {
        assert_eq!(step_index(4, 0, 1), 0);
    }

    // ---- reanchorIndex

    #[test]
    fn reanchor_follows_a_hit_as_output_appends_below_it() {
        let fresh = [m(10, 0, 2), m(45, 3, 2), m(47, 0, 2)];
        assert_eq!(reanchor_index(m(40, 3, 2), 50, &fresh, 55), Some(1));
    }

    #[test]
    fn reanchor_follows_a_hit_when_a_capped_history_drops_lines_from_the_top() {
        // Same line count, but 5 new lines pushed the window: the hit moved up by 5.
        let old = m(40, 1, 2);
        assert_eq!(
            reanchor_index(old, 100, &[m(35, 1, 2), m(40, 1, 2)], 100),
            Some(1)
        );
        assert_eq!(reanchor_index(old, 100, &[m(35, 1, 2)], 105), Some(0));
    }

    #[test]
    fn reanchor_falls_back_to_the_nearest_hit_then_none() {
        let old = m(40, 0, 1);
        assert_eq!(
            reanchor_index(old, 50, &[m(10, 0, 1), m(38, 0, 1)], 50),
            Some(1)
        );
        assert_eq!(reanchor_index(old, 50, &[], 50), None);
    }

    // ---- new: byte offsets, cells, and the regex crate

    #[test]
    fn offsets_are_utf8_bytes_and_map_to_cells_on_the_screen() {
        let r = find("你好 error", "error", PLAIN);
        // "你好 " is 7 bytes; the TS would say 3 UTF-16 units.
        assert_eq!(r.matches, [m(0, 7, 5)]);
        let mut model = crate::model::TermModel::new(12, 2);
        model.feed("你好 error".as_bytes());
        // Two wide glyphs and a space: the hit starts at cell 5.
        assert_eq!(
            match_cells_on(&model, 0, 12, r.matches[0]),
            CellSpan { x: 5, width: 5 }
        );
    }

    #[test]
    fn lookaround_and_backreferences_are_invalid_here() {
        let flags = SearchFlags {
            case_sensitive: false,
            regex: true,
        };
        for q in [r"a(?=b)", r"(?<!x)a", r"(a)\1"] {
            assert_eq!(
                find("ab", q, flags).error,
                Some(SearchError::InvalidRegex),
                "{q}"
            );
        }
        // Case folding is Unicode-aware.
        assert_eq!(find("ÉCOLE", "école", PLAIN).matches, [m(0, 0, 6)]);
    }
}
