//! Output the mock terminals print while a run measures something else, for a
//! `--features perf` build:
//!
//! - **Load panes** (`--load-panes` on the mock): hidden panes on the alternate screen,
//!   each redrawn 30 times a second like a TUI ([`tui_frame`]): about half its rows
//!   repainted per frame, a spinner and counters moving.
//! - **Dense screens** (`perf typing --screen dense|dense-stream`): the typed pane filled
//!   below its prompt rows with coloured words ([`dense_fill`]), and for `dense-stream` its
//!   bottom rows repainted 30 times a second while keys echo ([`stream_frame`]).
//! - **The flood** (`perf live --flood-panes`): one row of a hidden pane repainted 30 times a
//!   second on the alternate screen ([`flood_frame`]), so its scrollback never grows and the
//!   mock server's retained bytes stay small enough to subtract from a memory slope.
//!
//! Every frame is built by a pure function of its sequence number and the pane's size, and
//! pushed into the lane's stream with `MockSource::push_bytes`; nothing here runs a shell.

use std::cell::Cell;
use std::fmt::Write as _;
use std::rc::Rc;
use std::time::Duration;

use gpui_kit::{AsyncApp, Task};
use keitora_terminal::source::mock::MockSource;

/// 30 frames a second.
pub const FRAME_INTERVAL: Duration = Duration::from_millis(33);
/// The rows a dense fill leaves alone: the prompt and the typed text (300 keys wrapped at
/// 200 columns fit in two).
pub const PROMPT_ROWS: u16 = 8;
/// The bottom rows a dense stream repaints.
pub const STREAM_ROWS: u16 = 6;
/// The most bytes one flood frame pushes.
pub const FLOOD_MAX_BYTES: usize = 160;
/// One dense word's width, in columns.
const WORD: usize = 8;
const SPINNER: [char; 4] = ['|', '/', '-', '\\'];

/// Move the cursor to `row` (0-based), column 1.
fn goto(out: &mut String, row: u16) {
    let _ = write!(out, "\x1b[{};1H", u32::from(row) + 1);
}

/// `text` cut or padded with spaces to exactly `cols` columns (every char here is one
/// column wide).
fn fit(text: &str, cols: usize) -> String {
    let mut s: String = text.chars().take(cols).collect();
    let n = s.chars().count();
    s.extend(std::iter::repeat_n(' ', cols - n));
    s
}

/// One TUI-style frame of a `cols` x `rows` screen at sequence `seq`: from the top, the
/// rows where `(row + seq)` is even are repainted (about half the screen per frame), each
/// in its own 256-colour foreground, with a spinner, a bar and counters that move with
/// `seq`.
pub fn tui_frame(seq: u64, cols: u16, rows: u16) -> Vec<u8> {
    let cols_n = usize::from(cols);
    let mut out = String::from("\x1b[H");
    for row in 0..rows {
        if !(u64::from(row) + seq).is_multiple_of(2) {
            continue;
        }
        goto(&mut out, row);
        let colour = 16 + (u64::from(row) * 7 + seq / 4) % 216;
        let _ = write!(out, "\x1b[38;5;{colour}m");
        let spinner = SPINNER[(seq % 4) as usize];
        let fill = ((seq + u64::from(row)) % 20) as usize;
        let bar: String = "#".repeat(fill) + &".".repeat(20 - fill);
        let text = format!(
            "\u{2502} task {row:02} {spinner} [{bar}] {seq:>8} {:>5}",
            (seq * 3 + u64::from(row)) % 10_000
        );
        out.push_str(&fit(&text, cols_n));
    }
    out.push_str("\x1b[0m");
    out.into_bytes()
}

/// The dense fill of a `cols` x `rows` pane: rows [`PROMPT_ROWS`] to the last, each
/// `cols / 8` eight-column words, every word in its own colour by `(row, word)`, between a
/// cursor save and restore so the prompt, the cursor and the typed rows are untouched.
pub fn dense_fill(cols: u16, rows: u16) -> Vec<u8> {
    let words = usize::from(cols) / WORD;
    let mut out = String::from("\x1b7");
    for row in PROMPT_ROWS..rows {
        goto(&mut out, row);
        for w in 0..words {
            let colour = 16 + (usize::from(row) * 31 + w * 7) % 216;
            let _ = write!(out, "\x1b[38;5;{colour}m");
            out.push_str(&fit(&format!("r{row:02}w{w:03}"), WORD));
        }
    }
    out.push_str("\x1b[0m\x1b8");
    out.into_bytes()
}

/// One frame of the dense stream at `seq`: the bottom [`STREAM_ROWS`] rows of the fill
/// repainted with `seq` in them, between a cursor save and restore. Never above the fill.
pub fn stream_frame(seq: u64, cols: u16, rows: u16) -> Vec<u8> {
    let from = rows.saturating_sub(STREAM_ROWS).max(PROMPT_ROWS);
    let mut out = String::from("\x1b7");
    for row in from..rows {
        goto(&mut out, row);
        let colour = 16 + (u64::from(row) * 13 + seq) % 216;
        let _ = write!(out, "\x1b[38;5;{colour}m");
        let text = format!("stream {seq:>8} row {row:02} ").repeat(8);
        out.push_str(&fit(&text, usize::from(cols)));
    }
    out.push_str("\x1b[0m\x1b8");
    out.into_bytes()
}

/// One flood frame at `seq`: a single row (cycling down the screen) repainted, at most
/// [`FLOOD_MAX_BYTES`] bytes.
pub fn flood_frame(seq: u64, cols: u16, rows: u16) -> Vec<u8> {
    let row = (seq % u64::from(rows.max(1))) as u16;
    let mut out = String::new();
    goto(&mut out, row);
    let width = usize::from(cols).min(FLOOD_MAX_BYTES - 24);
    out.push_str(&fit(&format!("flood {seq:>10} "), width));
    out.truncate(FLOOD_MAX_BYTES);
    out.into_bytes()
}

/// What a pushing task prints into its lane.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// A hidden load pane's TUI redraws, on the alternate screen.
    Tui,
    /// The typed pane's dense stream (the normal screen; the fill is pushed first).
    Stream,
    /// A hidden pane's one-row flood, on the alternate screen.
    Flood,
}

impl Kind {
    fn frame(self, seq: u64, cols: u16, rows: u16) -> Vec<u8> {
        match self {
            Kind::Tui => tui_frame(seq, cols, rows),
            Kind::Stream => stream_frame(seq, cols, rows),
            Kind::Flood => flood_frame(seq, cols, rows),
        }
    }

    fn alternate_screen(self) -> bool {
        matches!(self, Kind::Tui | Kind::Flood)
    }
}

/// The pushing tasks of one run, sharing a stop flag and a frame count.
pub struct MockLoad {
    mock: MockSource,
    kind: Kind,
    lanes: Vec<String>,
    stop: Rc<Cell<bool>>,
    frames: Rc<Cell<u64>>,
    _tasks: Vec<Task<()>>,
}

impl MockLoad {
    /// Start pushing `kind` frames into each lane of `lanes` (`(lane key, (cols, rows))`, the
    /// size at start), 30 a second each, until [`MockLoad::stop`].
    pub fn start(
        mock: &MockSource,
        kind: Kind,
        lanes: Vec<(String, (u16, u16))>,
        cx: &mut AsyncApp,
    ) -> MockLoad {
        let stop = Rc::new(Cell::new(false));
        let frames = Rc::new(Cell::new(0u64));
        let mut tasks = Vec::new();
        for (lane, (cols, rows)) in &lanes {
            if kind.alternate_screen() {
                mock.set_app_mode(lane, true, false);
            }
            let (mock, lane, cols, rows) = (mock.clone(), lane.clone(), *cols, *rows);
            let (stop, frames) = (stop.clone(), frames.clone());
            tasks.push(cx.spawn(async move |cx| {
                let mut seq = 0u64;
                loop {
                    cx.background_executor().timer(FRAME_INTERVAL).await;
                    if stop.get() {
                        break;
                    }
                    mock.push_bytes(&lane, &kind.frame(seq, cols, rows));
                    frames.set(frames.get() + 1);
                    seq += 1;
                }
            }));
        }
        MockLoad {
            mock: mock.clone(),
            kind,
            lanes: lanes.into_iter().map(|(l, _)| l).collect(),
            stop,
            frames,
            _tasks: tasks,
        }
    }

    /// The lanes it pushes into.
    pub fn lanes(&self) -> &[String] {
        &self.lanes
    }

    /// Stop pushing, leave the alternate screen, and give the frames pushed.
    pub fn stop(self) -> u64 {
        self.stop.set(true);
        if self.kind.alternate_screen() {
            for lane in &self.lanes {
                self.mock.set_app_mode(lane, false, false);
            }
        }
        self.frames.get()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The text of `bytes` split at every escape sequence: the printed runs only.
    fn printed_runs(bytes: &[u8]) -> Vec<String> {
        let text = String::from_utf8(bytes.to_vec()).unwrap();
        let mut runs = Vec::new();
        let mut cur = String::new();
        let mut chars = text.chars().peekable();
        while let Some(c) = chars.next() {
            if c == '\x1b' {
                if !cur.is_empty() {
                    runs.push(std::mem::take(&mut cur));
                }
                // ESC 7 / ESC 8 are one byte; a CSI runs to its final letter.
                if chars.next() == Some('[') {
                    for c in chars.by_ref() {
                        if c.is_ascii_alphabetic() {
                            break;
                        }
                    }
                }
            } else {
                cur.push(c);
            }
        }
        if !cur.is_empty() {
            runs.push(cur);
        }
        runs
    }

    /// Every row (0-based) a cursor move in `bytes` goes to.
    fn rows_moved_to(bytes: &[u8]) -> Vec<u16> {
        let text = String::from_utf8(bytes.to_vec()).unwrap();
        text.split("\x1b[")
            .skip(1)
            .filter_map(|s| {
                let end = s.find(|c: char| c.is_ascii_alphabetic())?;
                (&s[end..end + 1] == "H" && s[..end].contains(';')).then(|| {
                    let row: u16 = s[..end].split(';').next().unwrap().parse().unwrap();
                    row - 1
                })
            })
            .collect()
    }

    #[test]
    fn tui_frame_is_deterministic_and_sized() {
        let (cols, rows) = (120u16, 40u16);
        assert_eq!(tui_frame(7, cols, rows), tui_frame(7, cols, rows));
        assert_ne!(tui_frame(7, cols, rows), tui_frame(8, cols, rows));
        let f = tui_frame(7, cols, rows);
        assert!(f.starts_with(b"\x1b[H"));
        assert!(f.ends_with(b"\x1b[0m"));
        // Every printed run fits the width exactly.
        let runs = printed_runs(&f);
        assert!(!runs.is_empty());
        for r in &runs {
            assert_eq!(r.chars().count(), usize::from(cols), "{r:?}");
        }
        // About half the rows are repainted, alternating with the sequence.
        let a = rows_moved_to(&tui_frame(0, cols, rows));
        let b = rows_moved_to(&tui_frame(1, cols, rows));
        assert_eq!(a.len(), usize::from(rows) / 2);
        assert_eq!(b.len(), usize::from(rows) / 2);
        assert!(a.iter().all(|r| r % 2 == 0) && b.iter().all(|r| r % 2 == 1));
        assert!(a.iter().chain(&b).all(|r| *r < rows));
        // A narrow pane is still filled to its width, never past it.
        for r in printed_runs(&tui_frame(3, 10, 5)) {
            assert_eq!(r.chars().count(), 10);
        }
    }

    #[test]
    fn dense_fill_leaves_prompt_rows_untouched() {
        let (cols, rows) = (220u16, 70u16);
        let f = dense_fill(cols, rows);
        assert!(f.starts_with(b"\x1b7"), "saves the cursor first");
        assert!(f.ends_with(b"\x1b8"), "restores it last");
        let moved = rows_moved_to(&f);
        assert_eq!(moved.first(), Some(&PROMPT_ROWS));
        assert_eq!(moved.last(), Some(&(rows - 1)));
        assert_eq!(moved.len(), usize::from(rows - PROMPT_ROWS));
        // Each row is cols / 8 eight-column words, never past the width.
        let runs = printed_runs(&f);
        assert_eq!(
            runs.len(),
            usize::from(rows - PROMPT_ROWS) * (usize::from(cols) / 8)
        );
        assert!(runs.iter().all(|w| w.chars().count() == 8));
        assert_eq!(dense_fill(cols, rows), f);
        // The stream repaints only the bottom rows of the fill, and moves with `seq`.
        let s = stream_frame(5, cols, rows);
        assert!(s.starts_with(b"\x1b7") && s.ends_with(b"\x1b8"));
        let moved = rows_moved_to(&s);
        assert_eq!(moved.len(), usize::from(STREAM_ROWS));
        assert!(moved.iter().all(|r| *r >= PROMPT_ROWS && *r < rows));
        assert_ne!(stream_frame(6, cols, rows), s);
        for r in printed_runs(&s) {
            assert_eq!(r.chars().count(), usize::from(cols));
        }
        // A pane shorter than the prompt rows plus the stream never reaches the prompt.
        assert!(rows_moved_to(&stream_frame(0, 80, 10))
            .iter()
            .all(|r| *r >= PROMPT_ROWS));
    }

    #[test]
    fn a_flood_frame_is_one_short_row() {
        for seq in [0u64, 1, 59, 1_000_000] {
            let f = flood_frame(seq, 220, 60);
            assert!(f.len() <= FLOOD_MAX_BYTES, "{}", f.len());
            assert_eq!(rows_moved_to(&f), vec![(seq % 60) as u16]);
            assert!(String::from_utf8(f).unwrap().contains(&seq.to_string()));
        }
        assert_eq!(flood_frame(3, 40, 10), flood_frame(3, 40, 10));
    }
}
