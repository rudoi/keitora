//! The terminal model: an `alacritty_terminal::Term` fed by the pane's byte
//! stream.
//!
//! The model is a [`Screen`]: the stream resets it from a Snapshot, then feeds
//! it the Pane's raw VT bytes and the ordered events that have no byte form.
//! It is a sink: the Term drops every event it raises (`VoidListener`), so a
//! query in the output (a cursor report, a device attributes request, an OSC
//! colour query) is never answered from here; herdr owns those. Colours are
//! resolved to RGB through a [`Palette`] (the fixed dark one by default, or a
//! terminal theme's), so the UI never sees alacritty's colour types.
//!
//! **Scrollback is the model's.** The Term keeps [`SCROLLBACK_LINES`] of
//! history; a Snapshot's replay scrolls its older rows into it the way live
//! output does. Rows older than the Snapshot's arrive as history chunks into a
//! read-only [`HistoryArchive`] directly above that history (not shown on the
//! alternate screen, which has none).
//!
//! **The pane's rows** are one space, top to bottom: the archive, the Term's
//! history, its screen. An absolute row indexes it ([`TermModel::total_rows`],
//! [`TermModel::view_top`]); the model's [`crate::rows::RowReader`] reads it, so
//! selection, search, copy and links see archive and model as one buffer, and a
//! logical line that starts in the archive joins across the seam. Prepending a
//! chunk moves every absolute row down; a reset, a resize, a switch of screens
//! or a cleared history renumbers them ([`TermModel::take_row_shift`]).
//!
//! **The view** sits a display offset above the live tail, counted over that
//! whole space: a snapshot renders the rows there, with the cursor only at the
//! live tail (offset 0). Output while scrolled back leaves the view on the same
//! text; the pane returns it to the live tail on input.
//!
//! **The cursor hold** (Windows, once the pane turns it on): the snapshot's
//! cursor is the one its [`CursorReporter`] reports, so ConPTY's repair-cell
//! parks do not flicker; selection and links always use grid coordinates.
//!
//! **Modes the client does not act on.** ConPTY turns on win32-input-mode
//! (`?9001h`) and focus reporting (`?1004h`) when a shell starts. alacritty
//! ignores 9001, and the key encoder never switches to win32 input: keys keep
//! their VT encoding, which ConPTY accepts. Focus reporting is recorded in the
//! Term's modes but the pane sends no focus reports, so an app sees a terminal
//! that never reports focus (as before).

use alacritty_terminal::event::VoidListener;
use alacritty_terminal::grid::{Dimensions, Row, Scroll};
use alacritty_terminal::index::{Column, Line, Point};
use alacritty_terminal::term::cell::{Cell, Flags};
use alacritty_terminal::term::color::{Colors, COUNT as COLOR_COUNT};
use alacritty_terminal::term::test::TermSize;
use alacritty_terminal::term::{Config, Term, TermMode};
use alacritty_terminal::vte::ansi::{
    Color, CursorShape, CursorStyle, Handler, NamedColor, NamedPrivateMode, PrivateMode, Processor,
    Rgb as VteRgb,
};

use std::rc::Rc;
use std::time::Instant;

use alacritty_terminal::term::TermDamage;
use keitora_stream::{HistoryChunk, Screen, Snapshot, StateRecord, StreamEvent};

use crate::archive::HistoryArchive;
pub use crate::cursor_hold::Clock;
use crate::cursor_hold::{CursorReporter, HeldCursor, PassThrough};
use crate::render::row_key;

/// Lines of history each pane's model keeps (alacritty's own default). Storage
/// grows as output arrives, so an idle pane costs its screen, not the cap.
pub const SCROLLBACK_LINES: usize = 10_000;

/// Rows the Term's history may hold beyond [`SCROLLBACK_LINES`] while one feed
/// is parsed: the model trims back to the cap after it and so knows how many
/// rows went (alacritty drops them silently at its own limit). A feed that
/// scrolls more than this many rows past the cap renumbers the rows instead.
const EVICT_SLACK: usize = 1_000;

/// An RGB colour.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Rgb {
    pub r: u8,
    pub g: u8,
    pub b: u8,
}

impl Rgb {
    pub const fn new(r: u8, g: u8, b: u8) -> Self {
        Self { r, g, b }
    }

    /// Two thirds of the brightness, for SGR 2 (dim).
    pub fn dimmed(self) -> Self {
        let d = |v: u8| (u16::from(v) * 2 / 3) as u8;
        Self::new(d(self.r), d(self.g), d(self.b))
    }
}

impl From<VteRgb> for Rgb {
    fn from(c: VteRgb) -> Self {
        Self::new(c.r, c.g, c.b)
    }
}

/// The fixed dark palette: the 16 ANSI colours, then foreground, background
/// and cursor.
pub mod palette {
    use super::Rgb;

    pub const ANSI: [Rgb; 16] = [
        Rgb::new(0x1e, 0x1e, 0x1e), // black
        Rgb::new(0xcd, 0x31, 0x31), // red
        Rgb::new(0x0d, 0xbc, 0x79), // green
        Rgb::new(0xe5, 0xe5, 0x10), // yellow
        Rgb::new(0x24, 0x72, 0xc8), // blue
        Rgb::new(0xbc, 0x3f, 0xbc), // magenta
        Rgb::new(0x11, 0xa8, 0xcd), // cyan
        Rgb::new(0xe5, 0xe5, 0xe5), // white
        Rgb::new(0x66, 0x66, 0x66), // bright black
        Rgb::new(0xf1, 0x4c, 0x4c), // bright red
        Rgb::new(0x23, 0xd1, 0x8b), // bright green
        Rgb::new(0xf5, 0xf5, 0x43), // bright yellow
        Rgb::new(0x3b, 0x8e, 0xea), // bright blue
        Rgb::new(0xd6, 0x70, 0xd6), // bright magenta
        Rgb::new(0x29, 0xb8, 0xdb), // bright cyan
        Rgb::new(0xff, 0xff, 0xff), // bright white
    ];
    pub const FOREGROUND: Rgb = Rgb::new(0xd4, 0xd4, 0xd4);
    pub const BACKGROUND: Rgb = Rgb::new(0x12, 0x12, 0x14);
    pub const CURSOR: Rgb = Rgb::new(0xd4, 0xd4, 0xd4);

    /// xterm's 256-colour table: 16 ANSI, a 6×6×6 cube, then 24 greys.
    pub fn indexed(i: u8) -> Rgb {
        indexed_in(&ANSI, i)
    }

    /// [`indexed`] with `ansi` as the first 16 colours.
    pub fn indexed_in(ansi: &[Rgb; 16], i: u8) -> Rgb {
        match i {
            0..=15 => ansi[usize::from(i)],
            16..=231 => {
                let i = i - 16;
                let level = |v: u8| if v == 0 { 0 } else { 55 + v * 40 };
                Rgb::new(level(i / 36), level((i / 6) % 6), level(i % 6))
            }
            _ => {
                let g = 8 + (i - 232) * 10;
                Rgb::new(g, g, g)
            }
        }
    }
}

/// The colours a snapshot resolves through: the 16 ANSI colours (the 256-colour
/// cube and greys are fixed), and the default foreground, background and
/// cursor.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Palette {
    pub ansi: [Rgb; 16],
    pub foreground: Rgb,
    pub background: Rgb,
    pub cursor: Rgb,
}

impl Palette {
    /// The fixed dark palette.
    pub const DEFAULT: Palette = Palette {
        ansi: palette::ANSI,
        foreground: palette::FOREGROUND,
        background: palette::BACKGROUND,
        cursor: palette::CURSOR,
    };
}

impl Default for Palette {
    fn default() -> Self {
        Palette::DEFAULT
    }
}

/// Style bits of one cell that the painter needs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct CellStyle {
    pub bold: bool,
    pub italic: bool,
    pub underline: bool,
    pub strikeout: bool,
}

/// One resolved cell. Inverse and hidden are already applied to `fg`/`bg`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CellSnap {
    pub ch: char,
    pub fg: Rgb,
    pub bg: Rgb,
    pub style: CellStyle,
    /// The left half of a double-width character.
    pub wide: bool,
    /// The right half of a double-width character: paint nothing.
    pub spacer: bool,
}

/// Where the cursor is and whether it shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CursorSnap {
    pub row: usize,
    pub col: usize,
    pub visible: bool,
}

/// The viewport, resolved for painting. Rows are shared: a snapshot built
/// from an earlier one keeps the rows that did not change.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GridSnapshot {
    pub cols: usize,
    pub rows: Vec<Rc<[CellSnap]>>,
    /// Each row's [`crate::render::row_key`], computed once when it was built.
    pub keys: Vec<u64>,
    pub cursor: CursorSnap,
    /// The display offset it was built at (rows above the live tail).
    pub view: usize,
    /// The absolute row its first row shows ([`TermModel::view_top`]).
    pub top: usize,
}

/// How the pane's absolute rows moved since the last
/// [`TermModel::take_row_shift`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum RowShift {
    /// They stayed.
    #[default]
    None,
    /// Rows were put above them: each is this many rows further down.
    Down(usize),
    /// Rows above them went (the oldest history, at the scrollback cap): each
    /// is this many rows further up, and the ones that went are gone.
    Up(usize),
    /// They mean other rows now (a reset, a resize, a switch of screens, a
    /// cleared history).
    Renumbered,
}

impl RowShift {
    /// The move as rows down (negative: up); `None` when renumbered.
    fn net(self) -> Option<i64> {
        match self {
            RowShift::None => Some(0),
            RowShift::Down(n) => Some(n as i64),
            RowShift::Up(n) => Some(-(n as i64)),
            RowShift::Renumbered => None,
        }
    }

    fn from_net(net: i64) -> RowShift {
        match net {
            0 => RowShift::None,
            n if n > 0 => RowShift::Down(n as usize),
            n => RowShift::Up(n.unsigned_abs() as usize),
        }
    }
}

/// Why the pane's absolute rows were renumbered, which decides the archive's fate.
#[derive(Debug, Clone, Copy)]
enum Discontinuity {
    /// The app switched screens: the archive stays (hidden on the alternate one).
    ScreenSwitch,
    /// History was renumbered (a resize) or cleared (`ESC[3J`): the archive goes.
    Cleared,
    /// A Snapshot numbered history from this absolute server row.
    Snapshot(u64),
}

/// A Pane's screen as this crate sees it.
pub struct TermModel {
    term: Term<VoidListener>,
    parser: Processor,
    /// The Stream offset of the next byte the model expects: the last
    /// Snapshot's offset plus every byte fed since.
    offset: u64,
    /// Rows older than the Snapshot's history.
    archive: HistoryArchive,
    /// Archive rows the view sits above the top of the Term's history (only
    /// while the Term's view is at its top).
    archive_view: usize,
    /// The history window the pane asked for (the archive's cap counts it).
    window: u16,
    row_shift: RowShift,
    /// What the snapshot shows as the cursor: the true one until the pane
    /// turns the hold on.
    reporter: Box<dyn CursorReporter>,
    /// The colours an app had set when [`TermModel::snapshot_update`] last
    /// built rows.
    built_colors: Colors,
}

/// DEC private modes that switch screens: a state record or a mode event never
/// replays them, because entering a screen clears or swaps it; the Snapshot's
/// replay already left the right screen active.
const SCREEN_SWITCH_MODES: [u16; 3] = [47, 1047, 1049];

/// The DEC private modes vte names; any other number is unknown to the Term.
const NAMED_PRIVATE_MODES: [NamedPrivateMode; 17] = [
    NamedPrivateMode::CursorKeys,
    NamedPrivateMode::ColumnMode,
    NamedPrivateMode::Origin,
    NamedPrivateMode::LineWrap,
    NamedPrivateMode::BlinkingCursor,
    NamedPrivateMode::ShowCursor,
    NamedPrivateMode::ReportMouseClicks,
    NamedPrivateMode::ReportCellMouseMotion,
    NamedPrivateMode::ReportAllMouseMotion,
    NamedPrivateMode::ReportFocusInOut,
    NamedPrivateMode::Utf8Mouse,
    NamedPrivateMode::SgrMouse,
    NamedPrivateMode::AlternateScroll,
    NamedPrivateMode::UrgencyHints,
    NamedPrivateMode::SwapScreenAndSetRestoreCursor,
    NamedPrivateMode::BracketedPaste,
    NamedPrivateMode::SyncUpdate,
];

/// DEC private mode `mode` as the Term's handler takes it (what vte's parser
/// makes of `ESC [ ? mode h`).
fn private_mode(mode: u16) -> PrivateMode {
    NAMED_PRIVATE_MODES
        .iter()
        .find(|named| **named as u16 == mode)
        .map_or(PrivateMode::Unknown(mode), |&named| {
            PrivateMode::Named(named)
        })
}

/// A DECSCUSR style number (`ESC [ n SP q`) as the Term's handler takes it.
fn cursor_style(n: u8) -> Option<CursorStyle> {
    let shape = match n {
        1 | 2 => CursorShape::Block,
        3 | 4 => CursorShape::Underline,
        5 | 6 => CursorShape::Beam,
        _ => return None,
    };
    Some(CursorStyle {
        shape,
        blinking: n % 2 == 1,
    })
}

impl TermModel {
    pub fn new(cols: u16, rows: u16) -> Self {
        Self {
            term: headless_term(
                usize::from(cols),
                usize::from(rows),
                SCROLLBACK_LINES + EVICT_SLACK,
            ),
            parser: Processor::new(),
            offset: 0,
            archive: HistoryArchive::default(),
            archive_view: 0,
            window: 0,
            row_shift: RowShift::None,
            reporter: Box::new(PassThrough),
            built_colors: Colors::default(),
        }
    }

    /// The model for a pane that asked for `rows` of history window (the
    /// archive keeps that many plus what scrolling up fetches).
    pub fn with_history_window(mut self, rows: u16) -> Self {
        self.window = rows;
        self
    }

    /// Turn on the cursor hold, reading `clock` (Windows only: elsewhere the
    /// model always reports the true cursor and this does nothing).
    pub fn enable_cursor_hold(&mut self, clock: Clock) {
        #[cfg(windows)]
        {
            let current = true_cursor(&self.term);
            self.reporter = Box::new(crate::cursor_hold::Held::new(current, clock));
        }
        #[cfg(not(windows))]
        let _ = clock;
    }

    /// When the held cursor will be shown without more output: the pane wakes
    /// itself then to repaint. `None` while nothing is held.
    pub fn cursor_hold_deadline(&self) -> Option<Instant> {
        self.reporter.deadline()
    }

    /// Settle the held cursor on the true one now (a resize, a reset).
    fn settle_cursor(&mut self) {
        self.reporter.settle(&|| true_cursor(&self.term));
    }

    /// Rows the view sits above the live tail (0 is live), over the archive
    /// and the Term's history.
    pub fn display_offset(&self) -> usize {
        self.term.grid().display_offset() + self.archive_view
    }

    /// Whether the view is scrolled back into history (the "live" pill shows).
    pub fn scrolled_back(&self) -> bool {
        self.display_offset() > 0
    }

    /// Lines of the Term's own history above the screen (the archive not counted).
    pub fn history_len(&self) -> usize {
        self.term.grid().history_size()
    }

    /// The archive above the Term's history.
    pub fn archive(&self) -> &HistoryArchive {
        &self.archive
    }

    /// Archive rows in the pane's rows: none on the alternate screen.
    fn archive_shown(&self) -> usize {
        if self.alt_screen() {
            0
        } else {
            self.archive.len()
        }
    }

    /// Every row the pane has: the archive (not on the alternate screen), the
    /// Term's history, its screen.
    pub fn total_rows(&self) -> usize {
        self.archive_shown() + self.term.grid().total_lines()
    }

    /// The absolute row view row 0 shows.
    pub fn view_top(&self) -> usize {
        self.total_rows() - self.rows() - self.display_offset()
    }

    /// Whether the view shows the oldest row the pane has.
    pub fn at_top(&self) -> bool {
        self.view_top() == 0
    }

    /// Move the view `delta_lines` (positive: into history), clamped to the
    /// archive and history there are. Returns how far it actually moved.
    pub fn scroll_display(&mut self, delta_lines: i32) -> i32 {
        let before = self.display_offset();
        let history = self.history_len();
        let max = history + self.archive_shown();
        let target = (before as i64 + i64::from(delta_lines)).clamp(0, max as i64) as usize;
        let grid_target = target.min(history);
        self.archive_view = target - grid_target;
        let grid_now = self.term.grid().display_offset();
        self.term
            .scroll_display(Scroll::Delta(grid_target as i32 - grid_now as i32));
        target as i32 - before as i32
    }

    /// Back to the live tail. Returns how far the view moved (0 or negative).
    pub fn scroll_to_live(&mut self) -> i32 {
        let before = self.display_offset();
        self.archive_view = 0;
        self.term.scroll_display(Scroll::Bottom);
        -(before as i32)
    }

    /// How the absolute rows moved since the last call (the pane carries its
    /// selection along, or drops it).
    pub fn take_row_shift(&mut self) -> RowShift {
        std::mem::take(&mut self.row_shift)
    }

    /// Every absolute row moved `by` rows down (negative: up).
    fn move_rows(&mut self, by: i64) {
        self.row_shift = match self.row_shift.net() {
            Some(net) => RowShift::from_net(net + by),
            None => RowShift::Renumbered,
        };
    }

    /// Back to [`SCROLLBACK_LINES`] after a feed scrolled the Term's history
    /// past it: how many of the oldest rows went, or `None` when the feed
    /// reached the Term's own limit, where alacritty dropped more uncounted.
    fn trim_history(&mut self) -> Option<usize> {
        let history = self.history_len();
        if history <= SCROLLBACK_LINES {
            return Some(0);
        }
        let grid = self.term.grid_mut();
        grid.update_history(SCROLLBACK_LINES);
        grid.update_history(SCROLLBACK_LINES + EVICT_SLACK);
        (history < SCROLLBACK_LINES + EVICT_SLACK).then_some(history - SCROLLBACK_LINES)
    }

    /// `n` of the history's oldest rows went at the cap: every absolute row
    /// moves up by them, and by the archive, which no longer sits directly
    /// above the history and so goes until the next Snapshot (a view inside it
    /// moves to the top of the history).
    fn rows_evicted(&mut self, n: usize) {
        if n == 0 {
            return;
        }
        let archive = self.archive.len();
        if self.archive.first_row().is_some() || archive > 0 {
            self.archive.clear();
        }
        if self.archive_view > 0 {
            self.archive_view = 0;
            self.term.scroll_display(Scroll::Top);
        }
        self.move_rows(-((n + archive) as i64));
    }

    /// The absolute rows mean other rows now: the view leaves the archive, and
    /// the archive is kept (a switch of screens hides or shows it), dropped
    /// until the next Snapshot (a resize, a cleared history) or numbered anew.
    fn history_discontinuity(&mut self, kind: Discontinuity) {
        match kind {
            Discontinuity::ScreenSwitch => {}
            Discontinuity::Cleared => self.archive.clear(),
            Discontinuity::Snapshot(first_row) => self.archive.reset(first_row, self.window),
        }
        self.archive_view = 0;
        self.row_shift = RowShift::Renumbered;
    }

    /// Whether the archive would take older rows: the primary screen shows, a
    /// Snapshot numbered the archive (no resize or clear since), and its cap has
    /// room. Whether the server has any, and none is in flight, is the
    /// stream's to say (`StreamDiagnostics::can_fetch_older`).
    pub fn wants_older_history(&self) -> bool {
        !self.alt_screen() && self.archive.first_row().is_some() && !self.archive.is_full()
    }

    /// After output: a switch of screens renumbers the rows; a history that
    /// shrank on the primary screen was cleared (`ESC[3J`), so the archive goes
    /// too; history past the cap is trimmed, moving every row up by the rows
    /// that went (or renumbering them, when too many went to count); a view
    /// inside the archive stays on its text as history grows below.
    fn after_output(&mut self, alt_before: bool, history_before: usize) {
        let alt = self.alt_screen();
        if alt != alt_before {
            // Renumbered anyway: no count of rows that went is needed.
            if !alt {
                self.trim_history();
            }
            self.history_discontinuity(Discontinuity::ScreenSwitch);
        } else if alt {
            // The alternate screen keeps no history.
        } else if self.history_len() < history_before {
            self.history_discontinuity(Discontinuity::Cleared);
        } else {
            match self.trim_history() {
                Some(n) => self.rows_evicted(n),
                None => self.history_discontinuity(Discontinuity::Cleared),
            }
            if self.archive_view > 0 {
                self.term.scroll_display(Scroll::Top);
            }
        }
    }

    /// The row at absolute row `abs` (archive first, then the Term's history
    /// and screen).
    pub(crate) fn row_at(&self, abs: usize) -> Option<&Row<Cell>> {
        let shown = self.archive_shown();
        if abs < shown {
            return self.archive.row(abs);
        }
        let grid = self.term.grid();
        let g = abs - shown;
        (g < grid.total_lines()).then(|| &grid[Line(g as i32 - grid.history_size() as i32)])
    }

    /// Whether absolute row `abs` continues the row above it (alacritty marks
    /// the row that wrapped on its last cell), across the archive's seam too.
    pub(crate) fn row_wrapped(&self, abs: usize) -> bool {
        abs > 0
            && abs < self.total_rows()
            && self
                .row_at(abs - 1)
                .and_then(|r| r.last())
                .is_some_and(|c| c.flags.contains(Flags::WRAPLINE))
    }

    /// The row view row `row` shows (the display offset applied).
    pub(crate) fn view_row(&self, row: usize) -> Option<&Row<Cell>> {
        if row >= self.rows() {
            return None;
        }
        self.row_at(self.view_top() + row)
    }

    /// The Stream offset of the next byte the model expects.
    pub fn stream_offset(&self) -> u64 {
        self.offset
    }

    /// Set or reset DEC private mode `mode` the way its sequence would, straight
    /// on the Term: no parser is involved (none is allocated), and a sequence
    /// the stream split across two feeds is never cut into. A screen switch is
    /// never applied.
    fn set_private_mode(&mut self, mode: u16, enabled: bool) {
        if SCREEN_SWITCH_MODES.contains(&mode) {
            return;
        }
        let mode = private_mode(mode);
        if enabled {
            self.term.set_private_mode(mode);
        } else {
            self.term.unset_private_mode(mode);
        }
    }

    /// What a state record carries beyond the replay: the DEC private modes
    /// (never a screen switch), the cursor style, position and visibility. The
    /// record's palette and default colours are not applied: the pane's
    /// terminal theme owns the default colours, and colours an app set itself
    /// arrive in the replay and the bytes after it.
    ///
    /// The record's cursor is an absolute screen cell, so it is placed on the
    /// grid directly, after the modes: `goto` would count it from the scroll
    /// region's top under origin mode (DECOM), and turning DECOM on homes it.
    fn apply_state(&mut self, state: &StateRecord) {
        for &(mode, enabled) in &state.modes {
            self.set_private_mode(mode, enabled);
        }
        self.term
            .set_cursor_style(cursor_style(state.cursor_style.min(6)));
        let (rows, cols) = (self.rows(), self.cols());
        let cursor = &mut self.term.grid_mut().cursor;
        cursor.point = Point::new(
            Line(usize::from(state.cursor_y).min(rows - 1) as i32),
            Column(usize::from(state.cursor_x).min(cols - 1)),
        );
        cursor.input_needs_wrap = false;
        self.set_private_mode(25, state.cursor_visible);
    }

    /// Resize the viewport (clamped to at least 1×1). A reflow that leaves
    /// history past the cap is trimmed back (a resize renumbers rows anyway).
    pub fn resize(&mut self, cols: u16, rows: u16) {
        let (cols, rows) = (cols.max(1), rows.max(1));
        self.term
            .resize(TermSize::new(usize::from(cols), usize::from(rows)));
        if !self.alt_screen() {
            self.trim_history();
        }
        self.settle_cursor();
    }

    /// `(cols, rows)`, as the Term has them.
    pub fn size(&self) -> (u16, u16) {
        let dim = |n: usize| u16::try_from(n).unwrap_or(u16::MAX);
        (dim(self.term.columns()), dim(self.term.screen_lines()))
    }

    /// The alacritty terminal, for readers (and the test that pins its event
    /// listener to `VoidListener`).
    pub fn term(&self) -> &Term<VoidListener> {
        &self.term
    }

    fn cols(&self) -> usize {
        self.term.columns()
    }

    fn rows(&self) -> usize {
        self.term.screen_lines()
    }

    /// Whether the app turned on bracketed paste (`?2004h`): only then is a
    /// paste wrapped in `ESC[200~ … ESC[201~`.
    pub fn bracketed_paste(&self) -> bool {
        self.term.mode().contains(TermMode::BRACKETED_PASTE)
    }

    /// Whether the app asked for application cursor keys (DECCKM).
    pub fn app_cursor(&self) -> bool {
        self.term.mode().contains(TermMode::APP_CURSOR)
    }

    /// Whether the app in the pane, not herdr's history, owns scrolling: the
    /// alternate screen (herdr turns a scroll into arrow keys) or any mouse
    /// reporting (herdr forwards the wheel as mouse reports).
    pub fn app_owns_scroll(&self) -> bool {
        self.term
            .mode()
            .intersects(TermMode::ALT_SCREEN | TermMode::MOUSE_MODE)
    }

    /// Whether the app is on the alternate screen (herdr's scroll offset means
    /// nothing there).
    pub fn alt_screen(&self) -> bool {
        self.term.mode().contains(TermMode::ALT_SCREEN)
    }

    /// The cursor as `(row, col)`.
    pub fn cursor(&self) -> (usize, usize) {
        let p = self.term.grid().cursor.point;
        (usize::try_from(p.line.0).unwrap_or(0), p.column.0)
    }

    /// The characters of screen row `row` without wide-character spacers;
    /// empty for a row out of range.
    fn row_chars(&self, row: usize) -> impl Iterator<Item = char> + '_ {
        let line = (row < self.rows())
            .then(|| self.row_at(self.total_rows() - self.rows() + row))
            .flatten();
        line.into_iter()
            .flat_map(|l| l.into_iter().take(self.cols()))
            .filter(|cell| !cell.flags.contains(Flags::WIDE_CHAR_SPACER))
            .map(|cell| cell.c)
    }

    /// The row's characters without wide-character spacers, trailing blanks
    /// trimmed. Empty for a row out of range.
    pub fn row_text(&self, row: usize) -> String {
        let mut s: String = self.row_chars(row).collect();
        s.truncate(s.trim_end().len());
        s
    }

    /// The character in a cell, if the cell exists.
    pub fn char_at(&self, row: usize, col: usize) -> Option<char> {
        (row < self.rows() && col < self.cols())
            .then(|| self.term.grid()[Line(row as i32)][Column(col)].c)
    }

    /// The OSC 8 hyperlink under cell `(row, col)` of the view (at the display
    /// offset): its URI and the columns `[from, to]` (inclusive) of the run of
    /// cells on that row carrying the same link. `None` when the cell has none
    /// (or is out of range).
    pub fn hyperlink_at(&self, row: usize, col: usize) -> Option<(String, usize, usize)> {
        if row >= self.rows() || col >= self.cols() {
            return None;
        }
        let line = self.view_row(row)?;
        let cell = |c: usize| (c < line.len()).then(|| &line[Column(c)]);
        let link = cell(col)?.hyperlink()?;
        let same = |c: usize| cell(c).and_then(Cell::hyperlink).is_some_and(|h| h == link);
        let mut from = col;
        while from > 0 && same(from - 1) {
            from -= 1;
        }
        let mut to = col;
        while to + 1 < self.cols() && same(to + 1) {
            to += 1;
        }
        Some((link.uri().to_string(), from, to))
    }

    /// The lowest row that **starts** with `marker` as a whole token (the next
    /// character, if any, is not alphanumeric). Output puts a marker at column
    /// 0; the echoed command line (`echo RDY_^3`) never does. Rows are
    /// compared in place; nothing is allocated.
    pub fn find_output_row(&self, marker: &str) -> Option<usize> {
        let first = marker.chars().next()?;
        (0..self.rows()).rev().find(|&r| {
            if self.char_at(r, 0) != Some(first) {
                return false;
            }
            let mut chars = self.row_chars(r);
            marker.chars().all(|m| chars.next() == Some(m))
                && !chars.next().is_some_and(char::is_alphanumeric)
        })
    }

    /// The viewport with colours resolved through the fixed dark palette.
    pub fn snapshot(&self) -> GridSnapshot {
        self.snapshot_with(&Palette::DEFAULT)
    }

    /// The viewport with colours resolved through `pal`. Colours an app set
    /// itself (OSC 4/10/11) still win over the palette.
    pub fn snapshot_with(&self, pal: &Palette) -> GridSnapshot {
        self.build_snapshot(pal, |_| None)
    }

    /// [`Self::snapshot_with`], rebuilding only the rows that changed since
    /// the last call: `prev` (the snapshot that call returned, through the
    /// same palette) lends the rest. Without `prev`, or when the size, the
    /// colours or the whole screen changed, every row is built; so is every
    /// row while the view is scrolled back, or was when `prev` was built
    /// (damage is tracked on the screen, not on the rows shown), unless the
    /// view still shows exactly `prev`'s history rows, which is then reused whole.
    pub fn snapshot_update(&mut self, prev: Option<&GridSnapshot>, pal: &Palette) -> GridSnapshot {
        if let Some(p) = prev.filter(|p| self.shows_same_history(p)) {
            self.term.reset_damage();
            return GridSnapshot {
                view: self.display_offset(),
                ..p.clone()
            };
        }
        self.built_colors = *self.term.colors();
        let (cols, rows) = (self.cols(), self.rows());
        let view = self.display_offset();
        let prev = prev.filter(|p| {
            p.cols == cols
                && p.rows.len() == rows
                && p.keys.len() == rows
                && p.view == 0
                && view == 0
        });
        let damaged: Option<Vec<bool>> = match (prev.is_some(), self.term.damage()) {
            (true, TermDamage::Partial(lines)) => {
                let mut d = vec![false; rows];
                for l in lines.filter(|l| l.is_damaged()) {
                    if let Some(slot) = d.get_mut(l.line) {
                        *slot = true;
                    }
                }
                Some(d)
            }
            _ => None,
        };
        self.term.reset_damage();
        self.build_snapshot(pal, |r| {
            let (p, d) = (prev?, damaged.as_ref()?);
            (!d[r]).then(|| (p.rows[r].clone(), p.keys[r]))
        })
    }

    /// Build a snapshot, taking row `r` from `reuse(r)` when it gives one.
    fn build_snapshot(
        &self,
        pal: &Palette,
        reuse: impl Fn(usize) -> Option<(Rc<[CellSnap]>, u64)>,
    ) -> GridSnapshot {
        let colors = self.term.colors();
        let resolve = |c: Color| -> Rgb {
            match c {
                Color::Spec(rgb) => rgb.into(),
                Color::Indexed(i) => colors[usize::from(i)]
                    .map(Rgb::from)
                    .unwrap_or_else(|| palette::indexed_in(&pal.ansi, i)),
                Color::Named(n) => colors[n].map(Rgb::from).unwrap_or_else(|| named(pal, n)),
            }
        };
        let view = self.display_offset();
        let blank = Cell::default();
        let (rows, keys): (Vec<Rc<[CellSnap]>>, Vec<u64>) = (0..self.rows())
            .map(|r| {
                if let Some(kept) = reuse(r) {
                    return kept;
                }
                let line = self.view_row(r);
                let cells: Rc<[CellSnap]> = (0..self.cols())
                    .map(|c| {
                        let cell = line
                            .filter(|l| c < l.len())
                            .map_or(&blank, |l| &l[Column(c)]);
                        let f = cell.flags;
                        let mut fg = resolve(cell.fg);
                        let mut bg = resolve(cell.bg);
                        if f.contains(Flags::DIM) {
                            fg = fg.dimmed();
                        }
                        if f.contains(Flags::INVERSE) {
                            std::mem::swap(&mut fg, &mut bg);
                        }
                        if f.contains(Flags::HIDDEN) {
                            fg = bg;
                        }
                        CellSnap {
                            ch: cell.c,
                            fg,
                            bg,
                            style: CellStyle {
                                bold: f.contains(Flags::BOLD),
                                italic: f.contains(Flags::ITALIC),
                                underline: f.intersects(Flags::ALL_UNDERLINES),
                                strikeout: f.contains(Flags::STRIKEOUT),
                            },
                            wide: f.contains(Flags::WIDE_CHAR),
                            spacer: f.contains(Flags::WIDE_CHAR_SPACER),
                        }
                    })
                    .collect();
                let key = row_key(&cells);
                (cells, key)
            })
            .unzip();
        let shown = self.reporter.shown(true_cursor(&self.term));
        let (row, col, visible) = (usize::from(shown.y), usize::from(shown.x), shown.visible);
        GridSnapshot {
            cols: self.cols(),
            rows,
            keys,
            // The cursor lives on the live screen: scrolled back, it is not shown.
            cursor: CursorSnap {
                row,
                col,
                visible: visible && view == 0,
            },
            view,
            top: self.view_top(),
        }
    }

    /// Whether `prev` still shows exactly what the view shows: both sit wholly
    /// above the screen on the same absolute rows (history and archive rows do
    /// not change while the history is under its cap, and a resize, a clear or
    /// a switch of screens moves the view), with the colours an app set
    /// unchanged. Output while scrolled back then needs no rebuild.
    fn shows_same_history(&self, prev: &GridSnapshot) -> bool {
        let rows = self.rows();
        let colors = self.term.colors();
        prev.cols == self.cols()
            && prev.rows.len() == rows
            && prev.view >= rows
            && self.display_offset() >= rows
            && prev.top == self.view_top()
            && self.history_len() < SCROLLBACK_LINES
            && (0..COLOR_COUNT).all(|i| colors[i] == self.built_colors[i])
    }
}

/// The stream's sink. The pane bumps its version and carries its selection
/// along after every pump that changed something; nothing here answers the
/// stream.
impl Screen for TermModel {
    /// Start over at the Snapshot's size: a cleared Term (no history, the view
    /// at the live tail) and a fresh parser, the replay fed through it (its
    /// older rows scroll into history the way live output does), then the
    /// state record on top. The archive starts over, numbered from the
    /// Snapshot's first history row.
    fn reset(&mut self, snapshot: &Snapshot) {
        self.resize(snapshot.cols, snapshot.rows);
        self.term.reset_state();
        // vte's Processor has no reset; a fresh one is its default state.
        self.parser = Processor::new();
        self.parser.advance(&mut self.term, snapshot.ansi());
        self.apply_state(snapshot.state());
        self.history_discontinuity(Discontinuity::Snapshot(snapshot.state().history_first_row));
        self.offset = snapshot.offset;
        self.settle_cursor();
    }

    fn feed(&mut self, bytes: &[u8]) {
        let before = self.reporter.before_feed(&|| true_cursor(&self.term));
        let (alt_before, history_before) = (self.alt_screen(), self.history_len());
        self.parser.advance(&mut self.term, bytes);
        self.offset += bytes.len() as u64;
        self.after_output(alt_before, history_before);
        self.reporter
            .fed(bytes, before, &|| true_cursor(&self.term));
    }

    /// A resize is the grid's new truth, and renumbers history (the archive
    /// goes until the next Snapshot); a mode set without bytes is applied to
    /// the Term. The default palette and the colour scheme are the pane's
    /// theme's to decide, so they change nothing here.
    fn event(&mut self, event: &StreamEvent) {
        match event {
            StreamEvent::Resize { cols, rows, .. } => {
                self.resize(*cols, *rows);
                self.history_discontinuity(Discontinuity::Cleared);
            }
            StreamEvent::Mode { mode, enabled } => {
                if !SCREEN_SWITCH_MODES.contains(mode) {
                    self.set_private_mode(*mode, *enabled);
                    self.reporter.fed(&[], None, &|| true_cursor(&self.term));
                }
            }
            StreamEvent::DefaultPalette { .. } | StreamEvent::ColorScheme { .. } => {}
        }
    }

    /// Older rows go above the archive; the view stays on its text (it counts
    /// from the live tail), and every absolute row moves down by the rows added.
    fn history(&mut self, chunk: &HistoryChunk) {
        let added = self.archive.prepend(chunk, self.cols());
        if added > 0 && !self.alt_screen() {
            self.move_rows(added as i64);
        }
    }
}

/// A Term that answers nothing (`VoidListener`) at `cols` x `lines` (each at
/// least 1), keeping `history` lines of scrollback.
pub(crate) fn headless_term(cols: usize, lines: usize, history: usize) -> Term<VoidListener> {
    let config = Config {
        scrolling_history: history,
        ..Config::default()
    };
    Term::new(
        config,
        &TermSize::new(cols.max(1), lines.max(1)),
        VoidListener,
    )
}

/// The cursor as painted, as the hold sees it: its cell on the screen (a wide
/// glyph's tail moved onto its head) and whether the app shows it. Read
/// straight off the grid, as alacritty's renderable cursor is (no vi mode).
fn true_cursor(term: &Term<VoidListener>) -> HeldCursor {
    let grid = term.grid();
    let mut point = grid.cursor.point;
    if grid[point].flags.contains(Flags::WIDE_CHAR_SPACER) {
        point.column.0 = point.column.0.saturating_sub(1);
    }
    let visible = term.mode().contains(TermMode::SHOW_CURSOR)
        && term.cursor_style().shape != CursorShape::Hidden;
    let clamp = |v: usize| u16::try_from(v).unwrap_or(u16::MAX);
    HeldCursor {
        x: clamp(point.column.0),
        y: clamp(usize::try_from(point.line.0).unwrap_or(0)),
        visible,
    }
}

/// A named colour in `pal`.
fn named(pal: &Palette, n: NamedColor) -> Rgb {
    let i = n as usize;
    match n {
        NamedColor::Foreground | NamedColor::BrightForeground => pal.foreground,
        NamedColor::Background => pal.background,
        NamedColor::Cursor => pal.cursor,
        NamedColor::DimForeground => pal.foreground.dimmed(),
        _ if i < 16 => pal.ansi[i],
        // DimBlack..=DimWhite follow Cursor in declaration order.
        _ => {
            let base = i - NamedColor::DimBlack as usize;
            pal.ansi[base.min(7)].dimmed()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use keitora_stream::{SnapshotPayload, SnapshotReason};
    #[cfg(windows)]
    use std::sync::Arc;

    fn model(cols: u16, rows: u16, bytes: &[u8]) -> TermModel {
        let mut m = TermModel::new(cols, rows);
        m.feed(bytes);
        m
    }

    /// A state record with nothing set: the cursor home and shown, no modes.
    fn plain_state(cols: u16, rows: u16) -> StateRecord {
        StateRecord {
            cols,
            rows,
            cell_width_px: 0,
            cell_height_px: 0,
            alternate_screen: false,
            primary_omitted: false,
            cursor_x: 0,
            cursor_y: 0,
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
            history_first_row: 0,
            oldest_row: 0,
            history_epoch: 0,
            history_rows_sent: 0,
            window_rows: 0,
        }
    }

    /// A Snapshot at `offset` replaying `ansi` at `cols` x `rows`, with `state`.
    fn snapshot(cols: u16, rows: u16, offset: u64, ansi: &[u8], state: StateRecord) -> Snapshot {
        Snapshot {
            offset,
            reason: SnapshotReason::Subscribe,
            cols,
            rows,
            payload: SnapshotPayload::VtReplay {
                ansi: ansi.to_vec(),
                state,
            },
        }
    }

    // A reset rebuilds the screen from the Snapshot alone: the size, the
    // replayed rows, and the state record's cursor and modes on top.
    #[test]
    fn a_reset_replays_the_snapshot_at_its_size_then_applies_its_state() {
        let mut m = model(20, 4, b"\x1b[31mold text\r\nmore\x1b[?1h\x1b[?2004h");
        assert!(m.app_cursor());
        let mut state = plain_state(30, 5);
        state.cursor_x = 3;
        state.cursor_y = 1;
        state.modes = vec![(2004, true), (1049, true)];
        m.reset(&snapshot(30, 5, 42, b"top\r\nnext", state));
        assert_eq!(m.size(), (30, 5));
        assert_eq!(m.row_text(0), "top");
        assert_eq!(m.row_text(1), "next");
        assert_eq!(m.row_text(2), "");
        assert_eq!(
            m.cursor(),
            (1, 3),
            "the state's cursor wins over the replay's"
        );
        assert!(!m.app_cursor(), "modes from before the reset are gone");
        assert!(m.bracketed_paste(), "the state's modes are applied");
        assert!(
            !m.alt_screen(),
            "a screen switch in the state is never replayed"
        );
        assert_eq!(m.snapshot().rows[0][0].fg, palette::FOREGROUND);
        assert_eq!(m.stream_offset(), 42);
        m.feed(b"!!");
        assert_eq!(m.row_text(1), "nex!!");
        assert_eq!(m.stream_offset(), 44, "every fed byte counts");
        // A hidden cursor in the state stays hidden.
        let mut state = plain_state(10, 2);
        state.cursor_visible = false;
        m.reset(&snapshot(10, 2, 0, b"", state));
        assert!(!m.snapshot().cursor.visible);
    }

    // A resize event is the grid's new size; a mode event sets its mode, but
    // never a screen switch; the palette and colour scheme change nothing.
    #[test]
    fn events_resize_and_set_modes_and_leave_the_colours_to_the_theme() {
        let mut m = model(20, 4, b"hi");
        m.event(&StreamEvent::Resize {
            cols: 30,
            rows: 6,
            cell_width_px: 8,
            cell_height_px: 16,
        });
        assert_eq!(m.size(), (30, 6));
        assert_eq!(m.row_text(0), "hi");
        m.event(&StreamEvent::Mode {
            mode: 1,
            enabled: true,
        });
        assert!(m.app_cursor());
        m.event(&StreamEvent::Mode {
            mode: 1049,
            enabled: true,
        });
        assert!(!m.alt_screen());
        let before = m.snapshot();
        m.event(&StreamEvent::DefaultPalette {
            palette: vec![[1, 2, 3]; 256],
        });
        m.event(&StreamEvent::ColorScheme { light: Some(true) });
        m.history(&HistoryChunk {
            before_row: 10,
            first_row: 0,
            oldest_row: 0,
            history_epoch: 0,
            rows: 1,
            ansi: b"older\r\n".to_vec(),
        });
        assert_eq!(m.snapshot(), before, "nothing a theme owns is touched");
        assert_eq!(m.stream_offset(), 2, "events cost no offset");
    }

    // A mode event between two halves of a split escape sequence does not
    // break the sequence: the made-up bytes go through a parser of their own.
    #[test]
    fn a_mode_event_never_cuts_into_a_split_sequence() {
        let mut m = model(20, 3, b"ab\x1b[3");
        m.event(&StreamEvent::Mode {
            mode: 2004,
            enabled: true,
        });
        m.feed(b"1mX");
        assert!(m.bracketed_paste());
        assert_eq!(m.row_text(0), "abX");
        assert_eq!(
            m.snapshot().rows[0][2].fg,
            palette::ANSI[1],
            "SGR 31 survived"
        );
    }

    // ConPTY's win32-input-mode and focus reporting requests change none of
    // the modes the key path reads.
    #[test]
    fn conpty_input_and_focus_mode_requests_leave_the_key_modes_alone() {
        let m = model(20, 3, b"\x1b[?9001h\x1b[?1004hPS>");
        assert_eq!(m.row_text(0), "PS>");
        assert!(!m.app_cursor());
        assert!(!m.bracketed_paste());
        assert!(!m.app_owns_scroll());
    }

    #[test]
    fn the_app_owns_scrolling_on_the_alternate_screen_or_with_mouse_reporting() {
        let mut m = model(10, 3, b"plain");
        assert!(!m.app_owns_scroll());
        m.feed(b"\x1b[?1049h");
        assert!(m.app_owns_scroll(), "alternate screen");
        assert!(m.alt_screen());
        m.feed(b"\x1b[?1049l");
        assert!(!m.app_owns_scroll());
        for on in [&b"\x1b[?1000h"[..], b"\x1b[?1002h", b"\x1b[?1003h"] {
            let mut m = model(10, 3, on);
            assert!(m.app_owns_scroll(), "{:?}", String::from_utf8_lossy(on));
            assert!(
                !m.alt_screen(),
                "mouse reporting is not the alternate screen"
            );
            m.feed(b"\x1b[?1000l\x1b[?1002l\x1b[?1003l");
            assert!(!m.app_owns_scroll());
        }
        // SGR encoding alone (1006) reports nothing.
        assert!(!model(10, 3, b"\x1b[?1006h").app_owns_scroll());
        // A reset clears the modes.
        let mut m = model(10, 3, b"\x1b[?1049h\x1b[?1000h");
        m.reset(&snapshot(10, 3, 0, b"x", plain_state(10, 3)));
        assert!(!m.app_owns_scroll());
    }

    #[test]
    fn plain_text_and_crlf_rows() {
        let m = model(20, 4, b"hello\r\nworld  ");
        assert_eq!(m.row_text(0), "hello");
        assert_eq!(m.row_text(1), "world");
        assert_eq!(m.row_text(2), "");
        assert_eq!(m.row_text(99), "");
        assert_eq!(m.cursor(), (1, 7));
    }

    #[test]
    fn sgr_named_256_and_truecolor() {
        let m = model(
            20,
            2,
            b"\x1b[31mR\x1b[0m\x1b[38;5;196mI\x1b[38;2;1;2;3;48;5;240mT\x1b[0m\x1b[1;7mV\x1b[0mD",
        );
        let s = m.snapshot();
        let row = &s.rows[0];
        assert_eq!(row[0].ch, 'R');
        assert_eq!(row[0].fg, palette::ANSI[1]);
        assert_eq!(row[0].bg, palette::BACKGROUND);
        assert_eq!(row[1].fg, Rgb::new(255, 0, 0), "cube index 196");
        assert_eq!(row[2].fg, Rgb::new(1, 2, 3));
        assert_eq!(row[2].bg, Rgb::new(88, 88, 88), "grey index 240");
        // Inverse swaps; bold is a style bit.
        assert_eq!(row[3].fg, palette::BACKGROUND);
        assert_eq!(row[3].bg, palette::FOREGROUND);
        assert!(row[3].style.bold);
        assert_eq!(row[4].fg, palette::FOREGROUND);
        assert!(!row[4].style.bold);
    }

    #[test]
    fn a_palette_recolours_defaults_and_ansi_but_not_truecolor() {
        let pal = Palette {
            ansi: [Rgb::new(1, 1, 1); 16],
            foreground: Rgb::new(2, 2, 2),
            background: Rgb::new(3, 3, 3),
            cursor: Rgb::new(4, 4, 4),
        };
        let m = model(
            10,
            1,
            b"a\x1b[31mb\x1b[38;5;9mc\x1b[38;2;9;9;9md\x1b[38;5;21me\x1b[7mf",
        );
        let row = &m.snapshot_with(&pal).rows[0];
        assert_eq!((row[0].fg, row[0].bg), (pal.foreground, pal.background));
        assert_eq!(row[1].fg, Rgb::new(1, 1, 1), "SGR 31 is ANSI red");
        assert_eq!(row[2].fg, Rgb::new(1, 1, 1), "index 9 is from the palette");
        assert_eq!(row[3].fg, Rgb::new(9, 9, 9), "truecolor is kept");
        assert_eq!(row[4].fg, Rgb::new(0, 0, 255), "the cube is fixed");
        assert_eq!(
            row[5].bg,
            Rgb::new(0, 0, 255),
            "inverse swaps the resolved colours"
        );
        assert_eq!(m.snapshot(), m.snapshot_with(&Palette::default()));
        assert_eq!(palette::indexed_in(&pal.ansi, 3), Rgb::new(1, 1, 1));
    }

    #[test]
    fn palette_cube_and_greys() {
        assert_eq!(palette::indexed(16), Rgb::new(0, 0, 0));
        assert_eq!(palette::indexed(231), Rgb::new(255, 255, 255));
        assert_eq!(palette::indexed(21), Rgb::new(0, 0, 255));
        assert_eq!(palette::indexed(232), Rgb::new(8, 8, 8));
        assert_eq!(palette::indexed(255), Rgb::new(238, 238, 238));
        assert_eq!(palette::indexed(9), palette::ANSI[9]);
    }

    #[test]
    fn cursor_moves() {
        let mut m = model(20, 10, b"\x1b[5;10H");
        assert_eq!(m.cursor(), (4, 9));
        m.feed(b"\x1b[2A\x1b[3D");
        assert_eq!(m.cursor(), (2, 6));
        m.feed(b"\x1b[H");
        assert_eq!(m.cursor(), (0, 0));
        m.feed(b"\x1b[3;4Hx");
        assert_eq!(m.row_text(2), "   x");
        let s = m.snapshot();
        assert_eq!((s.cursor.row, s.cursor.col), (2, 4));
        assert!(s.cursor.visible);
        m.feed(b"\x1b[?25l");
        assert!(!m.snapshot().cursor.visible);
    }

    #[test]
    fn resize_clamps_to_one_cell() {
        let mut m = TermModel::new(80, 24);
        m.resize(30, 5);
        assert_eq!(m.size(), (30, 5));
        assert_eq!(m.snapshot().rows.len(), 5);
        assert_eq!(m.snapshot().rows[0].len(), 30);
        m.resize(0, 0);
        assert_eq!(m.size(), (1, 1));
    }

    #[test]
    fn wide_chars_take_two_cells() {
        let m = model(10, 2, "aあb".as_bytes());
        let s = m.snapshot();
        assert_eq!(s.rows[0][1].ch, 'あ');
        assert!(s.rows[0][1].wide);
        assert!(s.rows[0][2].spacer);
        assert_eq!(s.rows[0][3].ch, 'b');
        assert_eq!(m.row_text(0), "aあb");
        assert_eq!(m.char_at(0, 1), Some('あ'));
        assert_eq!(m.char_at(0, 10), None);
        assert_eq!(m.char_at(2, 0), None);
        assert_eq!(m.cursor(), (0, 4));
    }

    #[test]
    fn an_update_rebuilds_only_the_damaged_rows() {
        let pal = Palette::DEFAULT;
        let mut m = model(20, 6, b"one\r\ntwo\r\nthree\r\nfour");
        let first = m.snapshot_update(None, &pal);
        assert_eq!(first, m.snapshot_with(&pal));
        // Nothing changed: every row but the cursor's (always rebuilt) is the
        // same allocation.
        let same = m.snapshot_update(Some(&first), &pal);
        let kept = |a: &GridSnapshot, b: &GridSnapshot| -> Vec<bool> {
            (0..a.rows.len())
                .map(|r| Rc::ptr_eq(&a.rows[r], &b.rows[r]))
                .collect()
        };
        assert_eq!(
            kept(&same, &first),
            vec![true, true, true, false, true, true]
        );
        // Row 1 rewritten (the cursor moves there from row 3): only those two
        // are rebuilt.
        m.feed(b"\x1b[2;1HTWO");
        let next = m.snapshot_update(Some(&same), &pal);
        assert_eq!(next, m.snapshot_with(&pal), "the same as a full build");
        assert_eq!(
            kept(&next, &same),
            vec![true, false, true, false, true, true]
        );
        assert_ne!(next.keys[1], same.keys[1]);
        assert_eq!(next.keys[0], same.keys[0]);
        // A new colour, or a full frame: every row is rebuilt.
        let before = m.snapshot_update(None, &pal);
        m.feed(b"\x1b]4;1;rgb:01/02/03\x07");
        let after = m.snapshot_update(Some(&before), &pal);
        assert_eq!(after, m.snapshot_with(&pal));
        assert!(kept(&after, &before).iter().all(|k| !k));
        m.reset(&snapshot(20, 6, 0, b"fresh", plain_state(20, 6)));
        let full = m.snapshot_update(Some(&after), &pal);
        assert_eq!(full, m.snapshot_with(&pal));
        assert!(kept(&full, &after).iter().all(|k| !k));
        let before = m.snapshot_update(None, &pal);
        m.resize(10, 3);
        let after = m.snapshot_update(Some(&before), &pal);
        assert_eq!((after.rows.len(), after.cols), (3, 10));
        assert_eq!(after, m.snapshot_with(&pal));
    }

    #[test]
    fn updates_match_full_builds_over_a_stream_of_writes() {
        let pal = Palette::DEFAULT;
        let mut m = TermModel::new(12, 5);
        let mut snap = m.snapshot_update(None, &pal);
        let writes: [&[u8]; 8] = [
            b"hello",
            b"\r\nworld\x1b[31m red",
            b"\x1b[3;3H\x1b[1mbold\x1b[0m",
            b"\r\n\r\n\r\nscrolls the screen up",
            b"\x1b[1;1H\x1b[K",
            "\x1b[5;1Hあい".as_bytes(),
            b"\x1b[?25l",
            b"\x1b[2;2H\x1b[7mX\x1b[0m",
        ];
        for w in writes {
            m.feed(w);
            snap = m.snapshot_update(Some(&snap), &pal);
            assert_eq!(snap, m.snapshot_with(&pal), "after {w:?}");
        }
    }

    #[test]
    fn app_cursor_mode_toggles() {
        let mut m = TermModel::new(10, 2);
        assert!(!m.app_cursor());
        m.feed(b"\x1b[?1h");
        assert!(m.app_cursor());
        m.feed(b"\x1b[?1l");
        assert!(!m.app_cursor());
    }

    #[test]
    fn find_output_row_ignores_the_echoed_command() {
        let mut m = model(40, 6, b"echo RDY_^3\r\n");
        assert_eq!(m.find_output_row("RDY_3"), None);
        let mut m2 = model(40, 6, b"C:\\t>echo RDY_^3\r\n");
        assert_eq!(m2.find_output_row("RDY_3"), None);
        m.feed(b"RDY_3\r\n");
        assert_eq!(m.find_output_row("RDY_3"), Some(1));
        m2.feed(b"RDY_30\r\n");
        assert_eq!(m2.find_output_row("RDY_3"), None, "a longer marker");
        // Positioned output, as a renderer draws it.
        let m3 = model(40, 6, b"\x1b[1;1Hecho END_^2\x1b[4;1H\x1b[32mEND_2\x1b[0m");
        assert_eq!(m3.find_output_row("END_2"), Some(3));
        assert_eq!(m3.find_output_row(""), None);
        // A marker that fills the row exactly, and one longer than the row.
        let m4 = model(5, 2, b"END_2");
        assert_eq!(m4.find_output_row("END_2"), Some(0));
        assert_eq!(m4.find_output_row("END_23"), None);
        // A wide character after the marker is not alphanumeric-joined text.
        let m5 = model(10, 2, "RDY_1 あ".as_bytes());
        assert_eq!(m5.find_output_row("RDY_1"), Some(0));
    }

    /// `n` numbered lines, each ended by CRLF.
    fn numbered(n: usize) -> Vec<u8> {
        (1..=n)
            .flat_map(|i| format!("line {i}\r\n").into_bytes())
            .collect()
    }

    /// The text of every row a snapshot shows.
    fn shown(s: &GridSnapshot) -> Vec<String> {
        s.rows
            .iter()
            .map(|r| {
                let t: String = r.iter().filter(|c| !c.spacer).map(|c| c.ch).collect();
                t.trim_end().to_string()
            })
            .collect()
    }

    // Lines that scroll off the screen are kept, up to the cap, and the view
    // starts at the live tail.
    #[test]
    fn output_scrolls_into_the_models_own_history() {
        let m = model(10, 4, &numbered(50));
        assert_eq!(m.history_len(), 47, "50 lines and the empty last row");
        assert_eq!(m.display_offset(), 0);
        assert!(!m.scrolled_back());
        assert_eq!(m.row_text(0), "line 48");
        assert_eq!(
            m.term().grid().total_lines(),
            51,
            "history first, then the screen"
        );
    }

    // A scroll moves the view by what history allows and reports the move;
    // the live tail is the floor.
    #[test]
    fn scroll_display_is_bounded_by_the_history_and_the_live_tail() {
        let mut m = model(10, 4, &numbered(10));
        assert_eq!(m.history_len(), 7);
        assert_eq!(m.scroll_display(3), 3);
        assert_eq!(m.display_offset(), 3);
        assert!(m.scrolled_back());
        assert_eq!(m.scroll_display(100), 4, "clamped to the top");
        assert_eq!(m.display_offset(), 7);
        assert_eq!(m.scroll_display(-2), -2);
        assert_eq!(m.scroll_display(-100), -5, "never below live");
        assert_eq!(m.display_offset(), 0);
        assert_eq!(m.scroll_display(-1), 0);
        m.scroll_display(4);
        assert_eq!(m.scroll_to_live(), -4);
        assert_eq!(m.scroll_to_live(), 0);
        // A fresh model has nothing to scroll.
        let mut empty = TermModel::new(10, 4);
        assert_eq!(empty.scroll_display(5), 0);
        assert_eq!(empty.history_len(), 0);
    }

    // Scrolled back, the snapshot shows the history rows at the offset, never
    // the cursor, and every row is rebuilt: the view moved, so the damage the
    // term tracks on the screen says nothing about the rows shown.
    #[test]
    fn a_scrolled_back_snapshot_shows_history_without_the_cursor_and_rebuilds_every_row() {
        let pal = Palette::DEFAULT;
        let mut m = model(10, 4, &numbered(10));
        let live = m.snapshot_update(None, &pal);
        assert_eq!(shown(&live), ["line 8", "line 9", "line 10", ""]);
        assert!(live.cursor.visible);
        assert_eq!(live.view, 0);
        // alacritty marks the whole term damaged when the offset changes.
        m.term.reset_damage();
        m.scroll_display(2);
        assert!(matches!(m.term.damage(), TermDamage::Full));
        let back = m.snapshot_update(Some(&live), &pal);
        assert_eq!(shown(&back), ["line 6", "line 7", "line 8", "line 9"]);
        assert!(!back.cursor.visible, "the cursor is on the live screen");
        assert_eq!(back.view, 2);
        assert_eq!(back, m.snapshot_with(&pal), "the same as a full build");
        assert!((0..4).all(|r| !Rc::ptr_eq(&back.rows[r], &live.rows[r])));
        // Still scrolled back, nothing changed: rebuilt all the same.
        let again = m.snapshot_update(Some(&back), &pal);
        assert!((0..4).all(|r| !Rc::ptr_eq(&again.rows[r], &back.rows[r])));
        // Back at the live tail: the rows from before, rebuilt once more.
        m.scroll_to_live();
        let home = m.snapshot_update(Some(&again), &pal);
        assert_eq!(shown(&home), shown(&live));
        assert!(home.cursor.visible);
        assert_eq!(home, m.snapshot_with(&pal));
        assert!((0..4).all(|r| !Rc::ptr_eq(&home.rows[r], &again.rows[r])));
    }

    // Output while scrolled back leaves the view on the same text: the offset
    // grows by the lines that scrolled in.
    #[test]
    fn output_while_scrolled_back_leaves_the_view_in_place() {
        let mut m = model(10, 4, &numbered(10));
        m.scroll_display(3);
        let before = shown(&m.snapshot());
        m.feed(b"more 1\r\nmore 2\r\n");
        assert_eq!(m.display_offset(), 5);
        assert_eq!(shown(&m.snapshot()), before);
        m.scroll_to_live();
        assert_eq!(m.row_text(1), "more 1");
    }

    // A reset replays the Snapshot from an empty history: the replay's older
    // rows scroll into history and the view is back at the live tail.
    #[test]
    fn a_reset_starts_history_over_from_the_replay_at_the_live_tail() {
        let mut m = model(10, 4, &numbered(30));
        m.scroll_display(10);
        let replay = numbered(6);
        m.reset(&snapshot(10, 4, 0, &replay, plain_state(10, 4)));
        assert_eq!(m.display_offset(), 0);
        assert_eq!(m.history_len(), 3, "only the replay's rows");
        let mut state = plain_state(10, 4);
        state.cursor_y = 3;
        m.reset(&snapshot(10, 4, 0, &replay, state));
        assert_eq!(m.row_text(0), "line 4");
        assert_eq!(m.scroll_display(3), 3);
        assert_eq!(shown(&m.snapshot())[0], "line 1");
    }

    // The view row a link is read on follows the display offset.
    #[test]
    fn a_hyperlink_is_read_on_the_row_the_view_shows() {
        let osc = |uri: &str| format!("\u{1b}]8;;{uri}\u{1b}\\");
        let mut out = format!("{}old{}\r\n", osc("https://example.com/a"), osc(""));
        for i in 0..6 {
            out.push_str(&format!("row {i}\r\n"));
        }
        let mut m = model(10, 3, out.as_bytes());
        assert_eq!(m.hyperlink_at(0, 0), None);
        m.scroll_display(10);
        assert_eq!(
            m.hyperlink_at(0, 1),
            Some(("https://example.com/a".to_string(), 0, 2))
        );
    }

    /// A clock the test moves by hand.
    #[cfg(windows)]
    fn fake_clock() -> (Arc<std::sync::Mutex<Instant>>, Clock) {
        let now = Arc::new(std::sync::Mutex::new(Instant::now()));
        let read = now.clone();
        (now, Arc::new(move || *read.lock().unwrap()))
    }

    #[cfg(windows)]
    fn advance(clock: &std::sync::Mutex<Instant>, ms: u64) {
        *clock.lock().unwrap() += std::time::Duration::from_millis(ms);
    }

    // With the hold on, a jump of the cursor (a ConPTY repair cell) is not
    // shown until its window passes; the deadline says when, and the grid
    // cursor (selection, links, the gate) is never held.
    #[cfg(windows)]
    #[test]
    fn the_held_cursor_waits_out_a_jump_and_the_grid_cursor_does_not() {
        use crate::cursor_hold::{MAX_HOLD, SETTLE};
        let (clock, read) = fake_clock();
        let mut m = model(20, 6, b"\x1b[3;5H");
        m.enable_cursor_hold(read);
        let start = *clock.lock().unwrap();
        assert_eq!(m.cursor_hold_deadline(), None);
        // A park two rows up.
        m.feed(b"\x1b[1;1H");
        assert_eq!(m.cursor(), (0, 0), "the grid has the true cursor");
        let s = m.snapshot();
        assert_eq!((s.cursor.row, s.cursor.col), (2, 4), "still the caret");
        assert_eq!(m.cursor_hold_deadline(), Some(start + MAX_HOLD));
        advance(&clock, 99);
        assert_eq!(m.snapshot().cursor.row, 2);
        advance(&clock, 1);
        let s = m.snapshot();
        assert_eq!(
            (s.cursor.row, s.cursor.col),
            (0, 0),
            "shown at its deadline"
        );
        // A small step on the same row waits the short window.
        m.feed(b"\x1b[1;3H");
        let at = *clock.lock().unwrap();
        assert_eq!(m.cursor_hold_deadline(), Some(at + SETTLE));
        assert_eq!(m.snapshot().cursor.col, 0);
        advance(&clock, 20);
        assert_eq!(m.snapshot().cursor.col, 2);
    }

    // Plain typing echo (printable bytes only, further along the same row)
    // settles at once; an echo wrapped in cursor moves takes the hold.
    #[cfg(windows)]
    #[test]
    fn plain_typing_echo_settles_at_once_and_a_wrapped_echo_is_held() {
        let (clock, read) = fake_clock();
        let mut m = model(20, 4, b"PS> ");
        m.enable_cursor_hold(read);
        m.feed(b"a");
        assert_eq!(m.snapshot().cursor.col, 5);
        assert_eq!(m.cursor_hold_deadline(), None, "nothing held");
        m.feed("é".as_bytes());
        assert_eq!(m.snapshot().cursor.col, 6, "UTF-8 text is printable");
        // ConPTY's echo positions the cursor around the character: held.
        m.feed(b"\x1b[1;8Hb\x1b[1;9H");
        assert_eq!(m.snapshot().cursor.col, 6);
        assert!(m.cursor_hold_deadline().is_some());
        advance(&clock, 20);
        assert_eq!(m.snapshot().cursor.col, 8);
        // A printable chunk that ends on another row is not the fast path.
        let mut w = model(4, 4, b"");
        let (_clock, read) = fake_clock();
        w.enable_cursor_hold(read);
        w.feed(b"abcde");
        assert_eq!(w.cursor(), (1, 1));
        assert_eq!(w.snapshot().cursor.row, 0, "a row change is held");
        // A chunk with nothing printable in it (a backspace) is held too.
        let mut b = model(20, 4, b"PS> ab");
        let (_c, read) = fake_clock();
        b.enable_cursor_hold(read);
        b.feed(b"\x08");
        assert_eq!(b.snapshot().cursor.col, 6);
    }

    // A resize or a reset settles the held cursor on the true one at once.
    #[cfg(windows)]
    #[test]
    fn a_resize_or_a_reset_settles_the_held_cursor() {
        let (_clock, read) = fake_clock();
        let mut m = model(20, 6, b"\x1b[3;5H");
        m.enable_cursor_hold(read);
        m.feed(b"\x1b[1;1H");
        assert_eq!(m.snapshot().cursor.row, 2);
        m.resize(30, 6);
        assert_eq!(m.cursor_hold_deadline(), None);
        assert_eq!(m.snapshot().cursor.row, 0);
        m.feed(b"\x1b[4;4H");
        assert!(m.cursor_hold_deadline().is_some());
        let mut state = plain_state(30, 6);
        state.cursor_y = 5;
        m.reset(&snapshot(30, 6, 0, b"", state));
        assert_eq!(m.cursor_hold_deadline(), None);
        assert_eq!(m.snapshot().cursor.row, 5);
    }

    // Without the hold the snapshot shows the true cursor at every step.
    #[test]
    fn without_the_hold_the_cursor_is_the_grids() {
        let mut m = model(20, 6, b"\x1b[3;5H");
        m.feed(b"\x1b[1;1H");
        assert_eq!(m.snapshot().cursor.row, 0);
        assert_eq!(m.cursor_hold_deadline(), None);
    }

    #[test]
    fn an_osc8_hyperlink_reports_its_uri_and_the_run_of_cells_it_covers() {
        let osc = |uri: &str| format!("\u{1b}]8;;{uri}\u{1b}\\");
        let text = format!(
            "see {}the docs{} now",
            osc("https://example.com/docs"),
            osc("")
        );
        let m = model(30, 2, text.as_bytes());
        assert_eq!(m.row_text(0), "see the docs now");
        let link = Some(("https://example.com/docs".to_string(), 4, 11));
        assert_eq!(m.hyperlink_at(0, 4), link);
        assert_eq!(m.hyperlink_at(0, 11), link);
        assert_eq!(m.hyperlink_at(0, 3), None);
        assert_eq!(m.hyperlink_at(0, 12), None);
        assert_eq!(m.hyperlink_at(5, 0), None, "out of range");
    }

    // ---- the archive

    /// A model reset from a Snapshot that replays `ansi` at 10x4, whose history
    /// starts at absolute row `first` (the server keeps rows from 0), in epoch 1,
    /// then given archive chunks `[first - n, first)` of `row N` lines.
    fn archived(ansi: &[u8], first: u64, n: u64) -> TermModel {
        let mut m = TermModel::new(10, 4).with_history_window(500);
        let mut state = plain_state(10, 4);
        state.history_first_row = first;
        state.history_epoch = 1;
        state.cursor_y = 3;
        m.reset(&snapshot(10, 4, 0, ansi, state));
        if n > 0 {
            m.history(&chunk(first, first - n, 1));
        }
        m
    }

    fn chunk(before: u64, first: u64, epoch: u32) -> HistoryChunk {
        HistoryChunk {
            before_row: before,
            first_row: first,
            oldest_row: 0,
            history_epoch: epoch,
            rows: (before - first) as u16,
            ansi: (first..before)
                .flat_map(|r| format!("row {r}\r\n").into_bytes())
                .collect(),
        }
    }

    fn text_at(m: &TermModel, abs: usize) -> String {
        let s: String = crate::rows::RowReader::cells(m, abs)
            .unwrap()
            .iter()
            .map(|c| c.chars.as_str())
            .collect();
        s.trim_end().to_string()
    }

    // The archive sits directly above the model's history: absolute rows read it
    // first, the view scrolls into it, and a snapshot there renders its rows
    // without the cursor.
    #[test]
    fn the_view_scrolls_into_the_archive_above_the_history() {
        let mut m = archived(b"h1\r\nh2\r\na\r\nb\r\nc\r\nd", 20, 5);
        assert_eq!(m.history_len(), 2);
        assert_eq!(m.archive().len(), 5);
        assert_eq!(m.total_rows(), 5 + 2 + 4);
        assert_eq!(text_at(&m, 0), "row 15");
        assert_eq!(text_at(&m, 4), "row 19");
        assert_eq!(text_at(&m, 5), "h1");
        assert_eq!(m.take_row_shift(), RowShift::Renumbered, "the reset");
        assert_eq!(m.scroll_display(100), 7, "history and archive");
        assert!(m.at_top());
        let s = m.snapshot();
        assert_eq!(shown(&s), ["row 15", "row 16", "row 17", "row 18"]);
        assert!(!s.cursor.visible);
        assert_eq!(m.scroll_display(-6), -6);
        assert_eq!(shown(&m.snapshot()), ["h2", "a", "b", "c"]);
        assert_eq!(m.scroll_to_live(), -1);
        assert_eq!(shown(&m.snapshot()), ["a", "b", "c", "d"]);
    }

    // Output while the view is inside the archive leaves it on its text, also
    // when the model had no history of its own yet.
    #[test]
    fn output_while_the_view_is_in_the_archive_leaves_it_in_place() {
        let mut m = archived(b"a\r\nb\r\nc\r\nd", 20, 5);
        assert_eq!(m.history_len(), 0);
        m.scroll_display(2);
        let before = shown(&m.snapshot());
        assert_eq!(before[0], "row 18");
        m.feed(b"\r\ne\r\nf");
        assert_eq!(m.history_len(), 2);
        assert_eq!(shown(&m.snapshot()), before);
        assert_eq!(m.display_offset(), 4);
    }

    // Older rows go above: the view stays where it is and every absolute row
    // moves down by the rows added; a chunk that does not fit is dropped.
    #[test]
    fn a_chunk_goes_above_without_moving_the_view() {
        let mut m = archived(b"a\r\nb\r\nc\r\nd", 20, 5);
        m.take_row_shift();
        m.scroll_display(100);
        let top = m.view_top();
        assert!(m.wants_older_history());
        m.history(&chunk(15, 10, 1));
        assert_eq!(m.take_row_shift(), RowShift::Down(5));
        assert_eq!(m.view_top(), top + 5);
        assert_eq!(shown(&m.snapshot())[0], "row 15");
        assert_eq!(text_at(&m, 0), "row 10");
        m.history(&chunk(15, 10, 1));
        assert_eq!(m.take_row_shift(), RowShift::None, "not adjacent any more");
        assert_eq!(m.archive().len(), 10);
    }

    // Output while the view sits wholly in history keeps the same rows on view:
    // the snapshot is reused whole. A view that reaches the screen, or a colour
    // an app set, builds again.
    #[test]
    fn output_while_scrolled_into_history_reuses_the_snapshot() {
        let pal = Palette::DEFAULT;
        let mut m = model(10, 4, &numbered(50));
        m.scroll_display(10);
        let first = m.snapshot_update(None, &pal);
        m.feed(b"more\r\nlines\r\n");
        let next = m.snapshot_update(Some(&first), &pal);
        assert!(Rc::ptr_eq(&first.rows[0], &next.rows[0]), "reused");
        assert_eq!(next, m.snapshot_with(&pal), "and still right");
        m.feed(b"\x1b]4;1;rgb:12/34/56\x1b\\");
        let recoloured = m.snapshot_update(Some(&next), &pal);
        assert!(!Rc::ptr_eq(&next.rows[0], &recoloured.rows[0]));
        m.scroll_display(-10);
        let near = m.snapshot_update(Some(&recoloured), &pal);
        m.feed(b"x\r\n");
        let after = m.snapshot_update(Some(&near), &pal);
        assert!(
            !Rc::ptr_eq(&near.rows[0], &after.rows[0]),
            "the screen is on view"
        );
        assert_eq!(after, m.snapshot_with(&pal));
    }

    // A logical line that starts in the archive and ends in the model joins
    // across the seam: the archive's last row carries the wrap.
    #[test]
    fn a_wrap_joins_across_the_archive_seam() {
        let mut m = archived(b"klm\r\nb\r\nc\r\nd", 3, 0);
        // The chunk's ANSI runs past its last row, as a soft wrap would.
        m.history(&HistoryChunk {
            before_row: 3,
            first_row: 1,
            oldest_row: 0,
            history_epoch: 1,
            rows: 2,
            ansi: b"x\r\nabcdefghijk".to_vec(),
        });
        assert_eq!(m.archive().len(), 2);
        assert_eq!(text_at(&m, 1), "abcdefghij");
        assert!(crate::rows::RowReader::wrapped(&m, 2), "klm continues it");
        let lines = crate::history_search::SearchLines::read(&m);
        assert_eq!(lines.lines()[1], "abcdefghijklm");
    }

    // Search lines read again after output keep the archive's lines (but not
    // its last, which joins across the seam) and match a fresh read; a
    // prepend moves every row, so they are read again in full.
    #[test]
    fn search_lines_read_again_match_a_fresh_read() {
        use crate::history_search::SearchLines;
        let mut m = archived(b"klm\r\nb\r\nc\r\nd", 3, 0);
        m.history(&HistoryChunk {
            before_row: 3,
            first_row: 1,
            oldest_row: 0,
            history_epoch: 1,
            rows: 2,
            ansi: b"x\r\nabcdefghijk".to_vec(),
        });
        let lines = SearchLines::read(&m);
        m.feed(b"\r\nmore\r\nout");
        let again = lines.reread(&m);
        assert_eq!(again, SearchLines::read(&m));
        assert_eq!(again.lines()[1], "abcdefghijklm");
        m.history(&chunk(1, 0, 1));
        assert_eq!(again.reread(&m), SearchLines::read(&m));
    }

    // A resize renumbers history, so the archive goes until the next Snapshot;
    // so does a cleared history; the alternate screen hides it.
    #[test]
    fn a_resize_a_clear_and_the_alternate_screen_drop_or_hide_the_archive() {
        let mut m = archived(b"a\r\nb\r\nc\r\nd", 20, 5);
        m.take_row_shift();
        m.feed(b"\x1b[?1049h");
        assert_eq!(m.take_row_shift(), RowShift::Renumbered);
        assert_eq!(m.total_rows(), 4, "the alternate screen alone");
        assert_eq!(m.scroll_display(5), 0);
        assert!(!m.wants_older_history());
        m.feed(b"\x1b[?1049l");
        assert_eq!(m.take_row_shift(), RowShift::Renumbered);
        assert_eq!(m.total_rows(), 9, "back above the primary screen");

        m.feed(b"\r\ne\r\nf");
        m.feed(b"\x1b[3J");
        assert_eq!(m.take_row_shift(), RowShift::Renumbered);
        assert!(m.archive().is_empty());
        assert!(!m.wants_older_history());

        let mut m = archived(b"a\r\nb\r\nc\r\nd", 20, 5);
        m.scroll_display(3);
        m.event(&StreamEvent::Resize {
            cols: 12,
            rows: 4,
            cell_width_px: 0,
            cell_height_px: 0,
        });
        assert!(m.archive().is_empty());
        assert_eq!(m.display_offset(), 0);
        assert_eq!(m.take_row_shift(), RowShift::Renumbered);
        assert!(!m.wants_older_history());
    }

    // The state record's cursor is absolute: under origin mode with a scroll
    // region it lands on the same screen cell (not one counted from the
    // region's top), and the next cursor move is relative to the region.
    #[test]
    fn a_state_cursor_is_absolute_under_origin_mode() {
        let mut m = TermModel::new(20, 24);
        let mut state = plain_state(20, 24);
        state.cursor_x = 3;
        state.cursor_y = 10;
        state.modes = vec![(6, true)];
        m.reset(&snapshot(20, 24, 0, b"\x1b[5;20r", state));
        assert_eq!(m.cursor(), (10, 3));
        assert!(m.term().mode().contains(TermMode::ORIGIN));
        m.feed(b"\x1b[1;1H");
        assert_eq!(m.cursor(), (4, 0), "CUP counts from the region's top");
    }

    /// `n` lines `l0`..: each scrolls one row into history.
    fn lines_from(from: usize, n: usize) -> Vec<u8> {
        (from..from + n)
            .flat_map(|i| format!("\r\nl{i}").into_bytes())
            .collect()
    }

    // At the scrollback cap every new line pushes the oldest row out: absolute
    // rows keep their text by moving up (by the rows that went, and by the
    // archive, which no longer sits directly above the history and goes until
    // the next Snapshot), so a selection carried along still copies its text.
    #[test]
    fn at_the_scrollback_cap_rows_move_up_and_the_archive_goes() {
        let mut m = archived(b"a\r\nb\r\nc\r\nd", 20, 5);
        m.take_row_shift();
        m.feed(&lines_from(0, SCROLLBACK_LINES));
        assert_eq!(m.history_len(), SCROLLBACK_LINES);
        assert_eq!(m.take_row_shift(), RowShift::None, "nothing went yet");
        assert_eq!(m.archive().len(), 5);
        // Archive rows 0..5, then history a, b, c, d, l0, l1, ...
        let abs = 9 + 5000;
        assert_eq!(text_at(&m, abs), "l5000");
        use crate::selection::{SelPoint, SelectionModel};
        let mut sel = SelectionModel::new(10, 4);
        sel.select_span(SelPoint::new(abs as i64, 0), SelPoint::new(abs as i64, 5));

        m.feed(&lines_from(SCROLLBACK_LINES, 1));
        let shift = m.take_row_shift();
        assert_eq!(shift, RowShift::Up(1 + 5));
        assert!(m.archive().is_empty());
        assert!(!m.wants_older_history(), "nothing to fetch above it now");
        assert_eq!(m.history_len(), SCROLLBACK_LINES);
        assert_eq!(text_at(&m, 0), "b", "a went");
        assert_eq!(text_at(&m, abs - 6), "l5000");
        if let RowShift::Up(n) = shift {
            sel.shift_up(n);
        }
        assert_eq!(sel.copy_text(&m, false).as_deref(), Some("l5000"));

        m.feed(&lines_from(SCROLLBACK_LINES + 1, 3));
        assert_eq!(m.take_row_shift(), RowShift::Up(3));
        assert_eq!(text_at(&m, abs - 9), "l5000");
        // A selection whose text went goes too.
        sel.select_span(SelPoint::new(1, 0), SelPoint::new(1, 2));
        sel.shift_up(2);
        assert!(!sel.has_selection());
    }

    // More rows past the cap in one feed than the model can count renumber
    // every row; a view inside the archive moves to the top of the history.
    #[test]
    fn rows_past_the_cap_beyond_counting_renumber_and_the_view_leaves_the_archive() {
        let mut m = archived(b"a\r\nb\r\nc\r\nd", 20, 5);
        m.feed(&lines_from(0, SCROLLBACK_LINES));
        m.scroll_display(i32::MAX / 2);
        assert!(m.at_top(), "in the archive");
        m.take_row_shift();
        m.feed(&lines_from(SCROLLBACK_LINES, 2));
        assert_eq!(m.take_row_shift(), RowShift::Up(2 + 5));
        assert!(m.at_top(), "at the top of the history");
        assert_eq!(m.display_offset(), m.history_len());
        m.feed(&lines_from(SCROLLBACK_LINES + 2, EVICT_SLACK + 10));
        assert_eq!(m.take_row_shift(), RowShift::Renumbered);
        assert_eq!(m.history_len(), SCROLLBACK_LINES);
    }

    // A state record's cursor style and a mode event reach the Term exactly as
    // their sequences would through the parser.
    #[test]
    fn state_and_mode_events_match_their_sequences() {
        for style in 0..=6u8 {
            let mut by_state = TermModel::new(10, 3);
            let mut state = plain_state(10, 3);
            state.cursor_style = style;
            state.modes = vec![(1, true), (2004, true), (1000, true), (9001, true)];
            by_state.reset(&snapshot(10, 3, 0, b"", state));
            let by_bytes = model(
                10,
                3,
                format!("\x1b[{style} q\x1b[?1h\x1b[?2004h\x1b[?1000h").as_bytes(),
            );
            assert_eq!(
                by_state.term().cursor_style(),
                by_bytes.term().cursor_style(),
                "style {style}"
            );
            assert_eq!(*by_state.term().mode(), *by_bytes.term().mode());
        }
    }
}
