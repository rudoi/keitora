//! A scripted terminal source for tests and screenshots.
//!
//! Each lane has a small fake terminal: a history of lines, a prompt and a
//! line editor, so typing echoes, Enter runs `echo`/`cls`/`exit`, Backspace
//! deletes and Ctrl+C abandons the line. The fake terminal writes to an
//! in-memory stream server ([`MemServer`]), so a pane reaches it exactly as it
//! reaches a real one: through the handle's [`StreamTarget`], with a
//! [`keitora_term::stream::ByteStream`]. It writes the way a shell does: typing
//! echoes, and any other change erases the input line and writes the new lines
//! (each ended by a newline, so a long line wraps and lines scroll off the top
//! into the reader's own history) and the input line again; `cls` clears the
//! screen and that history. The shell turns bracketed paste on when it starts,
//! as PSReadLine does. The server's Snapshot replays everything the terminal
//! wrote, at the size the stream connects with.
//!
//! The shell listens in on the stream: input is typed into the line editor
//! (one bracketed block as a paste); a resize request becomes the server's
//! resize event, and the reader reflows. Everything a pane sends or asks is
//! recorded ([`MockSource::calls`]), and [`MockSource::inputs`] and
//! [`MockSource::stream_offset`] tell a test when a model has caught up.
//!
//! The content is placeholder text only: paths are `C:\Users\x\…`.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};
use unicode_width::UnicodeWidthChar;

use keitora_term::stream::{
    ClientMsg, Link, LinkError, LinkMsg, MemServer, PaneId, Size, StreamPort,
};

use super::lru::{end_stream, LruLanes};
use super::{
    ready, GateTiming, PaneEvent, PaneHandle, PaneSize, Pending, Readiness, SourceError,
    StreamTarget, TerminalSource,
};
use keitora_term::paste::{BRACKET_END, BRACKET_START};

/// A lane's starting content.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MockScript {
    /// Lines already printed, oldest first.
    pub lines: Vec<String>,
    /// The prompt the input line starts with.
    pub prompt: String,
}

/// The default prompt: a placeholder path.
pub const MOCK_PROMPT: &str = r"C:\Users\x\proj>";

impl Default for MockScript {
    fn default() -> Self {
        Self {
            lines: vec![
                "keitora mock terminal".into(),
                String::new(),
                format!("{MOCK_PROMPT}echo hello"),
                "hello".into(),
            ],
            prompt: MOCK_PROMPT.into(),
        }
    }
}

impl MockScript {
    /// `n` numbered lines (`line 1` … `line n`) before the prompt: a history
    /// long enough to scroll.
    pub fn numbered(n: usize) -> Self {
        Self {
            lines: (1..=n).map(|i| format!("line {i}")).collect(),
            prompt: MOCK_PROMPT.into(),
        }
    }
}

/// A failure the next open of a lane runs into.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MockFailure {
    /// The pane cannot be created.
    Create,
    /// The pane is created but attaching fails.
    Attach,
}

/// Everything a pane sent or asked, in order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MockCall {
    /// A stream connected: its hello takes control at this size.
    Takeover(PaneSize),
    /// Input with no control byte: typed text.
    Input(String),
    /// Input with a control byte: key bytes (Enter, Tab, an arrow).
    Bytes(Vec<u8>),
    /// Input that is one bracketed paste block, markers included.
    Paste(String),
    /// A resize request on the stream.
    Resize(PaneSize),
}

/// One lane's fake terminal.
#[derive(Debug, Clone)]
struct Term {
    history: Vec<String>,
    prompt: String,
    input: String,
    size: PaneSize,
    exited: bool,
    /// History lines already written to the stream.
    written: usize,
    /// The input line as last written (prompt and input), not yet ended by a
    /// newline; `None` when none is on screen.
    shown: Option<String>,
    /// `cls` ran since the last write: the screen and its history go.
    cleared: bool,
    /// The app is on the alternate screen.
    alt: bool,
    /// The app asked for mouse reporting.
    mouse: bool,
}

impl Term {
    fn new(script: &MockScript, size: PaneSize) -> Self {
        Self {
            history: script.lines.clone(),
            prompt: script.prompt.clone(),
            input: String::new(),
            size,
            exited: false,
            written: 0,
            shown: None,
            cleared: false,
            alt: false,
            mouse: false,
        }
    }

    /// The input line as shown (empty once the shell has exited).
    fn current_line(&self) -> String {
        if self.exited {
            String::new()
        } else {
            format!("{}{}", self.prompt, self.input)
        }
    }

    /// Every display row: each logical line cut at the width, oldest first, as
    /// the terminal wraps them (an input line that exactly fills its last row
    /// leaves the cursor on that row, waiting to wrap).
    fn rows(&self) -> Vec<String> {
        let cols = usize::from(self.size.cols).max(1);
        let current = (!self.exited).then(|| self.current_line());
        self.history
            .iter()
            .chain(current.as_ref())
            .flat_map(|line| display_rows(line, cols).into_iter().map(|(row, _)| row))
            .collect()
    }

    /// The cursor's cell as `(col, row)` on the screen: after the input line's
    /// last character, on the bottom row it reaches (an exactly full line keeps
    /// it on its last cell). `None` once the shell has exited.
    fn cursor_cell(&self) -> Option<(u16, u16)> {
        if self.exited {
            return None;
        }
        let cols = usize::from(self.size.cols).max(1);
        let row = self.rows().len().min(usize::from(self.size.rows)).max(1) - 1;
        // The input line's last row, in cells: the cursor follows its last glyph.
        let used = display_rows(&self.current_line(), cols)
            .last()
            .map_or(0, |(_, cells)| *cells);
        let col = used.min(cols - 1);
        let cell = |v: usize| u16::try_from(v).unwrap_or(u16::MAX);
        Some((cell(col), cell(row)))
    }

    /// The rows at the live tail, top first.
    fn visible(&self) -> Vec<String> {
        let rows = self.rows();
        let start = rows.len().saturating_sub(usize::from(self.size.rows));
        rows[start..].to_vec()
    }

    /// The bytes that bring the stream from what was last written to the
    /// terminal as it is now, written the way a shell writes: typing echoes
    /// the new characters; anything else erases the input line (back to its
    /// first row, then erase below) and writes the new lines, each ended by a
    /// newline, then the input line again. Lines that scroll off the top go
    /// into the reader's history; `cls` clears the screen and that history.
    fn catch_up_bytes(&mut self) -> Vec<u8> {
        let current = (!self.exited).then(|| self.current_line());
        let fresh = &self.history[self.written.min(self.history.len())..];
        let mut out = String::new();
        if self.cleared {
            out.push_str("\x1b[2J\x1b[3J\x1b[H");
            self.shown = None;
            self.cleared = false;
            for line in &self.history {
                out.push_str(line);
                out.push_str("\r\n");
            }
            if let Some(c) = &current {
                out.push_str(c);
            }
        } else {
            let typed = match (&self.shown, &current) {
                (Some(s), Some(c)) if fresh.is_empty() => c.strip_prefix(s.as_str()),
                _ => None,
            };
            if let Some(typed) = typed {
                out.push_str(typed);
            } else if fresh.is_empty() && self.shown == current {
                return Vec::new();
            } else {
                if let Some(s) = &self.shown {
                    let cols = usize::from(self.size.cols).max(1);
                    // Measured as the terminal shows it, as `rows` does.
                    let rows = display_rows(s, cols).len();
                    if rows > 1 {
                        out.push_str(&format!("\x1b[{}A", rows - 1));
                    }
                    out.push_str("\r\x1b[J");
                }
                for line in fresh {
                    out.push_str(line);
                    out.push_str("\r\n");
                }
                if let Some(c) = &current {
                    out.push_str(c);
                }
            }
        }
        self.written = self.history.len();
        self.shown = current;
        out.into_bytes()
    }

    /// Run the typed line.
    fn submit(&mut self) {
        let line = std::mem::take(&mut self.input);
        self.history.push(format!("{}{line}", self.prompt));
        // As cmd does: `a & b` runs both, and a caret escapes the next character.
        for cmd in line.split(" & ").map(str::trim) {
            if let Some(rest) = cmd.strip_prefix("echo ") {
                self.history.push(unescape_carets(rest));
            } else if let Some(lines) = for_echo(cmd) {
                self.history.extend(lines);
            } else if cmd.eq_ignore_ascii_case("cls") {
                self.history.clear();
                self.cleared = true;
            } else if cmd.eq_ignore_ascii_case("exit") {
                self.exited = true;
                break;
            }
        }
    }

    /// Feed typed text through the line editor; returns whether the shell
    /// exited because of it.
    fn type_text(&mut self, text: &str) -> bool {
        for c in text.chars() {
            if self.exited {
                break;
            }
            match c {
                '\r' | '\n' => self.submit(),
                '\x7f' | '\x08' => {
                    self.input.pop();
                }
                '\x03' => {
                    let line = std::mem::take(&mut self.input);
                    self.history.push(format!("{}{line}^C", self.prompt));
                }
                // An escape sequence (an arrow key, say): the mock has no
                // cursor editing, so the rest is dropped.
                '\x1b' => break,
                c if c.is_control() => {}
                c => self.input.push(c),
            }
        }
        self.exited
    }
}

/// cmd's counted loop over an echo, `for /l %i in (start,step,end) do @echo text %i`:
/// the lines it prints, or `None` for any other command.
fn for_echo(cmd: &str) -> Option<Vec<String>> {
    let rest = cmd.strip_prefix("for /l %i in (")?;
    let (range, body) = rest.split_once(") do @echo ")?;
    let nums: Vec<i64> = range
        .split(',')
        .map(|n| n.trim().parse().ok())
        .collect::<Option<_>>()?;
    let [start, step, end] = nums[..] else {
        return None;
    };
    if step <= 0 {
        return None;
    }
    let body = unescape_carets(body);
    let mut out = Vec::new();
    let mut n = start;
    while n <= end {
        out.push(body.replace("%i", &n.to_string()));
        n += step;
    }
    Some(out)
}

/// `line` cut into the rows a terminal `cols` cells wide shows it on, each with the
/// cells it fills. As the terminal measures them:
/// - an escape sequence takes no cells: a CSI runs to its final byte, and an OSC, DCS, PM,
///   APC or SOS string (an OSC 8 link's URL, say) to its BEL or string terminator, in
///   their 7-bit and 8-bit forms;
/// - a wide glyph takes two cells, moving whole to the next row when only one is left;
/// - a tab moves to the next 8-cell stop, never past the row's last cell;
/// - other control characters take none;
/// - a line that exactly fills its row doesn't start another, and an empty line is one
///   empty row.
///
/// (A wide glyph in a 1-cell row isn't modelled: a pane is never narrower than the PTY's
/// minimum width.)
fn display_rows(line: &str, cols: usize) -> Vec<(String, usize)> {
    let mut rows = vec![(String::new(), 0)];
    let mut chars = line.chars().peekable();
    while let Some(c) = chars.next() {
        let (row, used) = rows.last_mut().expect("never empty");
        // The sequence's kind, from its introducer (7-bit `ESC x` or the 8-bit C1 form).
        let intro = match c {
            '\x1b' => chars.peek().copied().map(|x| (true, x)),
            '\u{80}'..='\u{9f}' => Some((false, c)),
            _ => None,
        };
        if let Some((seven_bit, x)) = intro {
            row.push(c);
            if seven_bit {
                chars.next();
                row.push(x);
            }
            match x {
                // CSI: parameters, then a final byte.
                '[' | '\u{9b}' => {
                    for f in chars.by_ref() {
                        row.push(f);
                        if ('\x40'..='\x7e').contains(&f) {
                            break;
                        }
                    }
                }
                // A string: to BEL, ST (`ESC \`) or the 8-bit ST.
                ']' | 'P' | '^' | '_' | 'X' | '\u{9d}' | '\u{90}' | '\u{9e}' | '\u{9f}'
                | '\u{98}' => {
                    while let Some(f) = chars.next() {
                        row.push(f);
                        if f == '\x07' || f == '\u{9c}' {
                            break;
                        }
                        if f == '\x1b' && chars.peek() == Some(&'\\') {
                            row.push(chars.next().unwrap_or('\\'));
                            break;
                        }
                    }
                }
                // Any other escape is just its introducer and one char.
                _ => {}
            }
            continue;
        }
        if c == '\t' {
            row.push(c);
            *used = ((*used / 8 + 1) * 8).min(cols - 1).max(*used);
            continue;
        }
        let w = UnicodeWidthChar::width(c).unwrap_or(0);
        if *used + w > cols && *used > 0 {
            rows.push((c.to_string(), w));
        } else {
            row.push(c);
            *used += w;
        }
    }
    rows
}

/// cmd's caret escape: `^x` is `x`, and a trailing `^` is dropped.
fn unescape_carets(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        if c == '^' {
            out.extend(chars.next());
        } else {
            out.push(c);
        }
    }
    out
}

/// The live connection of an open lane: its id and the event channel.
#[derive(Debug)]
struct Conn {
    id: u64,
    tx: async_channel::Sender<PaneEvent>,
}

struct Lane {
    term: Term,
    /// The stream server this fake terminal writes to; a fresh terminal gets a
    /// fresh one, so its Snapshot replays only its own output.
    server: MemServer,
    /// Bytes pushed to `server` so far (the Stream offset it is at).
    pushed: u64,
    conn: Option<Conn>,
    calls: Vec<MockCall>,
    /// Input messages that reached the shell, over every connection.
    inputs: u64,
}

impl Lane {
    fn new(script: &MockScript, size: PaneSize) -> Self {
        let mut lane = Self {
            term: Term::new(script, size),
            server: MemServer::new(size),
            pushed: 0,
            conn: None,
            calls: Vec::new(),
            inputs: 0,
        };
        lane.start_shell();
        lane
    }

    /// A fresh terminal on a fresh server (Kill & Restart).
    fn renew(&mut self, script: &MockScript, size: PaneSize) {
        self.term = Term::new(script, size);
        self.server = MemServer::new(size);
        self.pushed = 0;
        self.start_shell();
    }

    /// What a shell writes when it starts: bracketed paste on (as PSReadLine
    /// does), then its screen.
    fn start_shell(&mut self) {
        self.push(b"\x1b[?2004h");
        self.catch_up();
    }

    fn send(&self, ev: PaneEvent) {
        if let Some(conn) = &self.conn {
            let _ = conn.tx.try_send(ev);
        }
    }

    fn is_conn(&self, id: u64) -> bool {
        self.conn.as_ref().is_some_and(|c| c.id == id)
    }

    fn push(&mut self, bytes: &[u8]) {
        self.server.push(bytes);
        self.pushed += bytes.len() as u64;
    }

    /// Write what changed since the last write (nothing when nothing did).
    fn catch_up(&mut self) {
        let bytes = self.term.catch_up_bytes();
        if !bytes.is_empty() {
            self.push(&bytes);
        }
        self.place_cursor();
    }

    /// Tell the server where the cursor is, for the next Snapshot's state
    /// record (the replay alone does not decide it).
    fn place_cursor(&mut self) {
        if let Some((x, y)) = self.term.cursor_cell() {
            self.server.set_cursor(x, y);
        }
    }

    /// End the open connection's events: the event stream ends after `last`.
    fn hang_up(&mut self, last: Option<PaneEvent>) {
        if let Some(conn) = self.conn.take() {
            end_stream(&conn.tx, last);
        }
    }

    /// The shell exits: its last screen, the stream's end, no more events.
    fn exit(&mut self) {
        self.term.exited = true;
        self.catch_up();
        self.server.exit();
        self.hang_up(None);
    }

    /// Input reached the shell: record it, type it, write what changed.
    fn input(&mut self, bytes: &[u8]) {
        self.calls.push(classify(bytes));
        let text = String::from_utf8_lossy(bytes);
        let typed = match text
            .strip_prefix(BRACKET_START)
            .and_then(|t| t.strip_suffix(BRACKET_END))
        {
            Some(pasted) => pasted.to_string(),
            None => text.into_owned(),
        };
        if !self.term.exited {
            let exited = self.term.type_text(&typed);
            if exited {
                self.exit();
            } else {
                self.catch_up();
            }
        }
        self.inputs += 1;
    }
}

/// What a test sees of one input message: one bracketed block is a paste,
/// input with a control byte is key bytes, the rest is typed text (the two
/// calls a pane used to make for keys and for text).
fn classify(bytes: &[u8]) -> MockCall {
    let text = String::from_utf8_lossy(bytes);
    let bracketed = text
        .strip_prefix(BRACKET_START)
        .and_then(|t| t.strip_suffix(BRACKET_END))
        .is_some_and(|t| !t.contains(BRACKET_END));
    if bracketed {
        MockCall::Paste(text.into_owned())
    } else if bytes.iter().any(|&b| b < 0x20 || b == 0x7f) {
        MockCall::Bytes(bytes.to_vec())
    } else {
        MockCall::Input(text.into_owned())
    }
}

#[derive(Default)]
struct Inner {
    scripts: HashMap<String, MockScript>,
    lanes: LruLanes<Lane>,
    failures: HashMap<String, MockFailure>,
    /// Lanes whose next open holds back [`PaneEvent::Ready`].
    hold_ready: HashSet<String>,
    /// Lanes whose next open hands the pane the cmd ready gate instead.
    gates: HashMap<String, (u32, GateTiming)>,
    next_conn: u64,
}

/// The scripted source. Clones share one state.
#[derive(Clone, Default)]
pub struct MockSource(Arc<Mutex<Inner>>);

impl std::fmt::Debug for MockSource {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MockSource").finish_non_exhaustive()
    }
}

impl MockSource {
    pub fn new() -> Self {
        Self::default()
    }

    fn with<R>(&self, f: impl FnOnce(&mut Inner) -> R) -> R {
        let mut guard = self.0.lock().unwrap_or_else(|e| e.into_inner());
        f(&mut guard)
    }

    /// Let `lane`'s pane go while `conn` is still its live connection.
    fn hang_up_conn(&self, lane: &str, conn: u64) {
        self.with_lane(lane, |l| {
            if l.is_conn(conn) {
                l.hang_up(None);
            }
        });
    }

    fn with_lane(&self, lane: &str, f: impl FnOnce(&mut Lane)) {
        self.with(|i| {
            if let Some(l) = i.lanes.get_mut(lane) {
                f(l);
            }
        });
    }

    /// Use `script` for `lane` the next time it starts fresh.
    pub fn set_script(&self, lane: &str, script: MockScript) {
        self.with(|i| i.scripts.insert(lane.to_string(), script));
    }

    /// Make the next open of `lane` fail.
    pub fn fail_next_open(&self, lane: &str, failure: MockFailure) {
        self.with(|i| i.failures.insert(lane.to_string(), failure));
    }

    /// Hold back [`PaneEvent::Ready`] on the next open of `lane`, until
    /// [`MockSource::send_ready`]: a shell still starting.
    pub fn hold_ready(&self, lane: &str) {
        self.with(|i| i.hold_ready.insert(lane.to_string()));
    }

    /// Hand the next open of `lane` the cmd ready gate for pane `n` at
    /// `timing` ([`Readiness::Gate`]) instead of reporting ready: the pane
    /// types into this fake cmd until its marker shows, as on a Scratch pane.
    pub fn gate_next_open(&self, lane: &str, n: u32, timing: GateTiming) {
        self.with(|i| i.gates.insert(lane.to_string(), (n, timing)));
    }

    /// Report `lane`'s held-back [`PaneEvent::Ready`] now.
    pub fn send_ready(&self, lane: &str) {
        self.with_lane(lane, |l| l.send(PaneEvent::Ready));
    }

    /// Push raw output into `lane`'s stream as is (a test hook).
    pub fn push_bytes(&self, lane: &str, bytes: &[u8]) {
        self.with_lane(lane, |l| l.push(bytes));
    }

    /// `lane`'s server now keeps `rows` rows of history from before the pane's
    /// output (`row N` each), of which a Snapshot carries at most `budget_rows`;
    /// it sends a fresh Snapshot, so the rest of the window arrives as chunks and
    /// older rows come on request (a test hook).
    pub fn serve_history(&self, lane: &str, rows: u64, budget_rows: u16) {
        self.with_lane(lane, |l| {
            l.server
                .history(rows, keitora_term::stream::HISTORY_ROWS_MAX, budget_rows);
            l.server.overflow();
        });
    }

    /// Every history request `lane`'s server got, in order: `(before_row, rows)`.
    pub fn history_requests(&self, lane: &str) -> Vec<(u64, u16)> {
        self.with(|i| {
            i.lanes
                .get(lane)
                .map(|l| l.server.history_requests())
                .unwrap_or_default()
        })
    }

    /// The history window every stream hello to `lane`'s server asked for.
    pub fn hello_windows(&self, lane: &str) -> Vec<u16> {
        self.with(|i| {
            i.lanes
                .get(lane)
                .map(|l| l.server.hellos().into_iter().map(|(_, w)| w).collect())
                .unwrap_or_default()
        })
    }

    /// Print `lines` into `lane` (program output): written above the input
    /// line, which is written again under them.
    pub fn push_output(&self, lane: &str, lines: &[&str]) {
        self.with_lane(lane, |l| {
            l.term.history.extend(lines.iter().map(|s| s.to_string()));
            l.catch_up();
        });
    }

    /// The app in `lane` enters or leaves the alternate screen (`alt`) and mouse
    /// reporting (`mouse`): the mode bytes go out on the stream as they are.
    pub fn set_app_mode(&self, lane: &str, alt: bool, mouse: bool) {
        self.with_lane(lane, |l| {
            let mut bytes = String::new();
            if alt != l.term.alt {
                bytes.push_str(if alt { "\x1b[?1049h" } else { "\x1b[?1049l" });
            }
            if mouse != l.term.mouse {
                bytes.push_str(if mouse { "\x1b[?1000h" } else { "\x1b[?1000l" });
            }
            l.term.alt = alt;
            l.term.mouse = mouse;
            if !bytes.is_empty() {
                l.push(bytes.as_bytes());
            }
        });
    }

    /// The pane's process exits: its stream ends ([`keitora_term::stream::EndReason::PaneExited`])
    /// and its events with it. The next open starts fresh.
    pub fn exit(&self, lane: &str) {
        self.with_lane(lane, Lane::exit);
    }

    /// Everything `lane`'s panes were asked to do, in order.
    pub fn calls(&self, lane: &str) -> Vec<MockCall> {
        self.with(|i| {
            i.lanes
                .get(lane)
                .map(|l| l.calls.clone())
                .unwrap_or_default()
        })
    }

    /// Input messages that reached `lane`'s shell so far.
    pub fn inputs(&self, lane: &str) -> u64 {
        self.with(|i| i.lanes.get(lane).map_or(0, |l| l.inputs))
    }

    /// The Stream offset `lane`'s server is at: a model fed everything so far
    /// has this [`keitora_term::model::TermModel::stream_offset`].
    pub fn stream_offset(&self, lane: &str) -> Option<u64> {
        self.with(|i| i.lanes.get(lane).map(|l| l.pushed))
    }

    /// `lane`'s rows at the live tail as text, top first.
    pub fn visible_text(&self, lane: &str) -> Vec<String> {
        self.with(|i| {
            i.lanes
                .get(lane)
                .map(|l| l.term.visible())
                .unwrap_or_default()
        })
    }
}

impl TerminalSource for MockSource {
    fn open(&self, lane: &str, size: PaneSize) -> Pending<Result<PaneHandle, SourceError>> {
        let result = self.with(|i| -> Result<PaneHandle, SourceError> {
            if i.lanes.get(lane).is_some_and(|l| l.conn.is_some()) {
                return Err(SourceError::AlreadyOpen(lane.to_string()));
            }
            match i.failures.remove(lane) {
                Some(MockFailure::Create) => {
                    return Err(SourceError::Create("mock create failed".into()))
                }
                Some(MockFailure::Attach) => {
                    return Err(SourceError::Attach("mock attach failed".into()))
                }
                None => {}
            }
            let script = i.scripts.get(lane).cloned().unwrap_or_default();
            i.next_conn += 1;
            let conn_id = i.next_conn;
            let gate = i.gates.remove(lane);
            let hold_ready = i.hold_ready.remove(lane) || gate.is_some();
            if i.lanes.get(lane).is_some() {
                i.lanes.touch(lane);
            } else {
                i.lanes.insert(lane, Lane::new(&script, size));
            }
            let Some(lane_state) = i.lanes.get_mut(lane) else {
                return Err(SourceError::ShutDown);
            };
            // An exited pane is recreated: Kill & Restart starts fresh.
            if lane_state.term.exited {
                lane_state.renew(&script, size);
            }
            let (tx, rx) = async_channel::unbounded();
            lane_state.conn = Some(Conn { id: conn_id, tx });
            if !hold_ready {
                lane_state.send(PaneEvent::Ready);
            }
            let detach = {
                let (lane, source) = (lane.to_string(), self.clone());
                move || source.hang_up_conn(&lane, conn_id)
            };
            let stream = StreamTarget {
                port: Arc::new(MockPort {
                    lane: lane.to_string(),
                    conn: conn_id,
                    source: self.clone(),
                }),
                pane: PaneId(lane.to_string()),
            };
            let readiness = match gate {
                Some((n, timing)) => Readiness::Gate { n, timing },
                None => Readiness::Reported,
            };
            Ok(PaneHandle::new(lane, rx, stream, readiness).with_detach(detach))
        });
        ready(result)
    }

    fn touch(&self, lane: &str) {
        self.with(|i| i.lanes.touch(lane));
    }

    fn close(&self, lane: &str) {
        // The fake terminal keeps its content: opening the lane again brings
        // the earlier output back (the "reattached" case).
        self.with_lane(lane, |l| l.hang_up(Some(PaneEvent::Evicted)));
    }

    fn restart(&self, lane: &str) {
        // Close it like an eviction, but mark the terminal as gone, so the
        // next open starts from the lane's script again.
        self.with_lane(lane, |l| {
            l.hang_up(Some(PaneEvent::Evicted));
            l.term.exited = true;
        });
    }

    fn lanes(&self) -> Vec<String> {
        self.with(|i| i.lanes.ordered(|l| l.conn.is_some()))
    }
}

/// The stream port of one open mock pane: a link to the lane's server, with
/// the shell listening in on what the client sends.
struct MockPort {
    lane: String,
    conn: u64,
    source: MockSource,
}

impl StreamPort for MockPort {
    /// The hello takes control at the pane's size; the Snapshot replays
    /// everything the shell wrote at that size (the terminal reflows it), with
    /// the cursor where the shell has it.
    fn open(
        &self,
        pane: &PaneId,
        size: Size,
        history_rows: u16,
    ) -> Result<Box<dyn Link>, LinkError> {
        self.source.with(|i| {
            let Some(l) = i.lanes.get_mut(&self.lane).filter(|l| l.is_conn(self.conn)) else {
                return Err(LinkError::Io("the mock pane was closed".into()));
            };
            let size = PaneSize::new(size.cols, size.rows);
            l.calls.push(MockCall::Takeover(size));
            l.term.size = size;
            l.place_cursor();
            let inner = l.server.port().open(pane, size, history_rows)?;
            Ok(Box::new(MockLink {
                inner,
                lane: self.lane.clone(),
                conn: self.conn,
                source: self.source.clone(),
            }) as Box<dyn Link>)
        })
    }
}

struct MockLink {
    inner: Box<dyn Link>,
    lane: String,
    conn: u64,
    source: MockSource,
}

impl Link for MockLink {
    fn recv(&self) -> Result<LinkMsg, LinkError> {
        self.inner.recv()
    }

    /// The server records input, then the shell types it (an `exit` ends the
    /// stream after that); a resize request becomes the server's resize event
    /// (the terminal reflows; the shell writes nothing). A link whose pane was
    /// closed or exited reaches nothing, and says
    /// so quietly: an error would make the stream drop the link before the
    /// pane read how it ended.
    fn send(&self, msg: ClientMsg) -> Result<(), LinkError> {
        self.source.with(|i| {
            let Some(l) = i.lanes.get_mut(&self.lane).filter(|l| l.is_conn(self.conn)) else {
                return Ok(());
            };
            match msg {
                ClientMsg::Input(bytes) => {
                    let sent = self.inner.send(ClientMsg::Input(bytes.clone()));
                    l.input(&bytes);
                    sent
                }
                ClientMsg::Resize(size) => {
                    let pane_size = PaneSize::new(size.cols, size.rows);
                    l.calls.push(MockCall::Resize(pane_size));
                    l.term.size = pane_size;
                    l.place_cursor();
                    self.inner.send(ClientMsg::Resize(size))
                }
                other => self.inner.send(other),
            }
        })
    }

    fn close(&self) {
        self.inner.close();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use futures::executor::block_on;
    use keitora_term::model::TermModel;
    use keitora_term::stream::{ByteStream, EndReason, Out, Pump};
    use std::time::{Duration, Instant};

    const LANE: &str = "proj/main";

    /// One open mock pane as the GPUI pane drives it: its handle, a byte
    /// stream to its target and the model the stream feeds.
    struct Client {
        h: PaneHandle,
        stream: ByteStream,
        model: TermModel,
        ended: Option<EndReason>,
        sent: u64,
    }

    fn open(src: &MockSource, lane: &str, cols: u16, rows: u16) -> Client {
        let h = block_on(src.open(lane, PaneSize::new(cols, rows))).expect("open");
        let target = h.stream().clone();
        let stream = ByteStream::connect(
            target.port,
            target.pane,
            PaneSize::new(cols, rows),
            0,
            Arc::new(|| {}),
        );
        let mut c = Client {
            h,
            stream,
            model: TermModel::new(cols, rows),
            ended: None,
            sent: 0,
        };
        c.settle(src, lane);
        c
    }

    impl Client {
        /// Pump until the shell took every input sent and the model holds
        /// every byte the server pushed (or the stream ended).
        fn settle(&mut self, src: &MockSource, lane: &str) {
            let start = Instant::now();
            loop {
                if let Pump::Ended(reason) = self.stream.pump(&mut self.model) {
                    self.ended = Some(reason);
                    return;
                }
                let caught_up = src.inputs(lane) >= self.sent
                    && src.stream_offset(lane) == Some(self.model.stream_offset());
                if caught_up {
                    return;
                }
                assert!(
                    start.elapsed() < Duration::from_secs(10),
                    "the stream never caught up: {:?}",
                    self.stream.diagnostics()
                );
                std::thread::sleep(Duration::from_millis(1));
            }
        }

        /// Pump until the stream ends: the last bytes can be read before the
        /// end itself, so being caught up does not mean it ended.
        fn wait_end(&mut self) {
            let start = Instant::now();
            while self.ended.is_none() {
                if let Pump::Ended(reason) = self.stream.pump(&mut self.model) {
                    self.ended = Some(reason);
                    return;
                }
                assert!(
                    start.elapsed() < Duration::from_secs(10),
                    "the stream never ended"
                );
                std::thread::sleep(Duration::from_millis(1));
            }
        }

        fn send(&mut self, bytes: &[u8]) {
            self.stream
                .send(Out::Input(bytes.to_vec()))
                .expect("input is sent");
            self.sent += 1;
        }

        fn screen(&mut self, src: &MockSource, lane: &str) -> Vec<String> {
            self.settle(src, lane);
            let (_, rows) = self.model.size();
            (0..usize::from(rows))
                .map(|r| self.model.row_text(r))
                .collect()
        }

        /// The source's events queued so far.
        fn events(&self) -> Vec<PaneEvent> {
            let mut out = Vec::new();
            while let Ok(ev) = self.h.events().try_recv() {
                out.push(ev);
            }
            out
        }
    }

    /// The rows the model's view shows (at its display offset), trimmed.
    fn view_text(model: &TermModel) -> Vec<String> {
        model
            .snapshot()
            .rows
            .iter()
            .map(|r| {
                let t: String = r.iter().filter(|c| !c.spacer).map(|c| c.ch).collect();
                t.trim_end().to_string()
            })
            .collect()
    }

    fn prompt_only(src: &MockSource, prompt: &str) {
        src.set_script(
            LANE,
            MockScript {
                lines: vec![],
                prompt: prompt.into(),
            },
        );
    }

    // An open reports ready and hands back a stream target; the stream's
    // hello takes control at the pane's size and the screen arrives through it.
    #[test]
    fn open_reports_ready_and_the_stream_takes_control_and_paints() {
        let src = MockSource::new();
        let mut c = open(&src, LANE, 40, 6);
        assert_eq!(c.events(), vec![PaneEvent::Ready]);
        assert_eq!(c.h.readiness(), Readiness::Reported);
        assert_eq!(
            src.calls(LANE),
            vec![MockCall::Takeover(PaneSize::new(40, 6))]
        );
        let rows = c.screen(&src, LANE);
        assert_eq!(rows[0], "keitora mock terminal");
        assert!(
            c.model.bracketed_paste(),
            "the shell turned bracketed paste on"
        );
        assert_eq!(src.lanes(), vec![LANE.to_string()]);
        // A second open of an open lane is refused.
        assert_eq!(
            block_on(src.open(LANE, PaneSize::new(40, 6))).unwrap_err(),
            SourceError::AlreadyOpen(LANE.into())
        );
    }

    #[test]
    fn restart_drops_the_content_while_close_keeps_it() {
        let src = MockSource::new();
        let mut c = open(&src, LANE, 40, 6);
        c.send(b"echo kept\r");
        c.settle(&src, LANE);
        src.close(LANE);
        assert!(c.events().contains(&PaneEvent::Evicted));
        drop(c);
        // A close keeps the earlier output: the reattach case.
        let mut c = open(&src, LANE, 40, 6);
        assert!(c.screen(&src, LANE).iter().any(|r| r == "kept"));
        src.restart(LANE);
        assert_eq!(c.events().last(), Some(&PaneEvent::Evicted));
        assert!(src.lanes().is_empty());
        drop(c);
        let mut c = open(&src, LANE, 40, 6);
        let rows = c.screen(&src, LANE);
        assert!(!rows.iter().any(|r| r == "kept"));
        assert_eq!(rows[0], "keitora mock terminal");
        // The trait's default restart is a close.
        struct Closing(std::cell::RefCell<Vec<String>>);
        impl TerminalSource for Closing {
            fn open(&self, _: &str, _: PaneSize) -> Pending<Result<PaneHandle, SourceError>> {
                ready(Err(SourceError::ShutDown))
            }
            fn touch(&self, _: &str) {}
            fn close(&self, lane: &str) {
                self.0.borrow_mut().push(lane.to_string());
            }
            fn lanes(&self) -> Vec<String> {
                Vec::new()
            }
        }
        let c = Closing(Default::default());
        c.restart("a");
        assert_eq!(*c.0.borrow(), vec!["a".to_string()]);
    }

    // The shell writes lines as a shell does: a long one wraps (the wrap is
    // marked), and lines that scroll off the top are the reader's history.
    #[test]
    fn the_shell_writes_lines_that_wrap_and_scroll_into_the_readers_history() {
        let src = MockSource::new();
        src.set_script(
            LANE,
            MockScript {
                lines: vec!["abcdefghij".into(), "x".into(), "y".into()],
                prompt: ">".into(),
            },
        );
        let mut c = open(&src, LANE, 4, 4);
        assert_eq!(c.screen(&src, LANE), vec!["ij", "x", "y", ">"]);
        assert_eq!(c.model.history_len(), 2, "abcd and efgh scrolled off");
        let bytes = src.with(|i| i.lanes.get(LANE).unwrap().server.bytes());
        assert!(
            bytes.ends_with(b"abcdefghij\r\nx\r\ny\r\n>"),
            "{:?}",
            String::from_utf8_lossy(&bytes)
        );
        // The Snapshot's state record puts the cursor where the shell has it.
        let state = src.with(|i| {
            let l = i.lanes.get(LANE).unwrap();
            l.server.last_snapshot().unwrap().state().clone()
        });
        assert_eq!((state.cursor_x, state.cursor_y), (1, 3));
        use keitora_term::rows::RowReader;
        assert!(c.model.wrapped(1) && c.model.wrapped(2), "one logical line");
        // The cursor sits after the prompt.
        assert_eq!(c.model.cursor(), (3, 1));
        assert_eq!(src.visible_text(LANE), vec!["ij", "x", "y", ">"]);
    }

    #[test]
    fn typing_echoes_and_enter_runs_echo() {
        let src = MockSource::new();
        prompt_only(&src, r"C:\Users\x\proj>");
        let mut c = open(&src, LANE, 30, 4);
        c.send(b"echo hx");
        c.send(b"\x7f");
        c.send(b"i");
        assert_eq!(c.screen(&src, LANE)[0], r"C:\Users\x\proj>echo hi");
        c.send(b"\r");
        let rows = c.screen(&src, LANE);
        assert_eq!(
            rows[..3],
            [
                r"C:\Users\x\proj>echo hi".to_string(),
                "hi".into(),
                r"C:\Users\x\proj>".into()
            ]
        );
        // Ctrl+C abandons the line; an arrow key's escape sequence is dropped.
        c.send(b"dir");
        c.send(b"\x1b[A");
        c.send(b"\x03");
        let rows = c.screen(&src, LANE);
        assert_eq!(rows[2], r"C:\Users\x\proj>dir^C");
        assert_eq!(rows[3], r"C:\Users\x\proj>");
        let calls = src.calls(LANE);
        assert!(calls.contains(&MockCall::Input("echo hx".into())));
        assert!(calls.contains(&MockCall::Bytes(b"\x7f".to_vec())));
        assert!(calls.contains(&MockCall::Bytes(b"\x1b[A".to_vec())));
    }

    #[test]
    fn a_ready_gate_line_clears_then_prints_its_marker() {
        let src = MockSource::new();
        src.set_script(
            LANE,
            MockScript {
                lines: vec!["old".into()],
                prompt: ">".into(),
            },
        );
        let mut c = open(&src, LANE, 30, 4);
        c.send(format!("cls & {}", crate::source::gate_cmd(7)).as_bytes());
        let rows = c.screen(&src, LANE);
        // The command line went with the clear; only the caret-free marker shows.
        assert_eq!(rows[..2], ["RDY_7".to_string(), ">".into()]);
        assert_eq!(
            c.model.find_output_row(&crate::source::gate_marker(7)),
            Some(0)
        );
        assert_eq!(unescape_carets("a^&b^^c^"), "a&b^c");
    }

    // One bracketed block is recorded as a paste and typed without its markers.
    #[test]
    fn a_bracketed_paste_is_recorded_and_typed() {
        let src = MockSource::new();
        prompt_only(&src, ">");
        let mut c = open(&src, LANE, 30, 4);
        c.send(b"\x1b[200~echo ab\r\x1b[201~");
        let rows = c.screen(&src, LANE);
        assert_eq!(rows[..3], [">echo ab".to_string(), "ab".into(), ">".into()]);
        assert!(src
            .calls(LANE)
            .contains(&MockCall::Paste("\x1b[200~echo ab\r\x1b[201~".into())));
        assert_eq!(
            classify(b"\x1b[200~a\x1b[201~b\x1b[201~"),
            MockCall::Bytes(b"\x1b[200~a\x1b[201~b\x1b[201~".to_vec()),
            "two end markers are not one block"
        );
    }

    // The history arrives as output, so the model scrolls it itself; herdr's
    // scroll is only recorded and its offset stays at the live tail.
    #[test]
    fn the_model_holds_the_history() {
        let src = MockSource::new();
        src.set_script(LANE, MockScript::numbered(20));
        let mut c = open(&src, LANE, 30, 5);
        // 20 lines + the prompt = 21 rows, 5 visible: 16 above.
        assert_eq!(c.model.history_len(), 16);
        assert_eq!(c.model.scroll_display(3), 3);
        assert_eq!(
            view_text(&c.model),
            vec!["line 14", "line 15", "line 16", "line 17", "line 18"]
        );
        assert_eq!(c.model.scroll_display(100), 13, "clamped to the top");
        assert_eq!(view_text(&c.model)[0], "line 1");
    }

    // An exit ends the stream (the pane's process exited) and the events;
    // typing `exit` does the same; the next open starts fresh.
    #[test]
    fn exit_ends_the_stream_and_reopen_starts_fresh() {
        let src = MockSource::new();
        let mut c = open(&src, LANE, 30, 5);
        c.events();
        src.exit(LANE);
        c.wait_end();
        assert_eq!(c.ended, Some(EndReason::PaneExited));
        assert!(c.h.events().is_closed());
        assert!(src.lanes().is_empty());
        drop(c);
        let mut c = open(&src, LANE, 30, 5);
        assert_eq!(c.screen(&src, LANE)[0], "keitora mock terminal");
        c.send(b"exit\r");
        c.wait_end();
        assert_eq!(c.ended, Some(EndReason::PaneExited));
    }

    #[test]
    fn injected_failures_hit_the_next_open_only() {
        let src = MockSource::new();
        src.fail_next_open(LANE, MockFailure::Create);
        assert!(matches!(
            block_on(src.open(LANE, PaneSize::new(10, 4))),
            Err(SourceError::Create(_))
        ));
        src.fail_next_open(LANE, MockFailure::Attach);
        assert!(matches!(
            block_on(src.open(LANE, PaneSize::new(10, 4))),
            Err(SourceError::Attach(_))
        ));
        assert!(block_on(src.open(LANE, PaneSize::new(10, 4))).is_ok());
    }

    // A closed pane's link reaches nothing: its input never reaches the shell
    // and its port opens no new link; reopening the lane reattaches.
    #[test]
    fn close_evicts_and_cuts_the_old_link_but_keeps_content_so_reopen_reattaches() {
        let src = MockSource::new();
        let mut c = open(&src, LANE, 30, 5);
        c.send(b"echo kept\r");
        c.settle(&src, LANE);
        c.events();
        src.close(LANE);
        assert_eq!(c.events(), vec![PaneEvent::Evicted]);
        assert!(c.h.events().is_closed());
        let before = src.calls(LANE).len();
        let _ = c.stream.send(Out::Input(b"late".to_vec()));
        std::thread::sleep(Duration::from_millis(20));
        assert_eq!(src.calls(LANE).len(), before, "nothing reached the shell");
        assert!(matches!(
            c.h.stream()
                .port
                .open(&c.h.stream().pane, Size::new(30, 5), 0),
            Err(LinkError::Io(_))
        ));
        drop(c);
        let mut again = open(&src, LANE, 30, 5);
        assert!(again.screen(&src, LANE).iter().any(|r| r == "kept"));
    }

    #[test]
    fn detach_ends_the_events() {
        let src = MockSource::new();
        let c = open(&src, LANE, 30, 5);
        c.events();
        c.h.detach();
        c.h.detach();
        assert!(c.h.events().is_closed());
    }

    // A resize request comes back as the server's resize event, and the
    // reader reflows: the screen keeps its bottom rows.
    #[test]
    fn a_resize_comes_back_as_an_event_and_the_reader_reflows() {
        let src = MockSource::new();
        src.set_script(LANE, MockScript::numbered(10));
        let mut c = open(&src, LANE, 30, 5);
        c.stream
            .send(Out::Resize(Size::new(20, 3)))
            .expect("resize is sent");
        let start = Instant::now();
        while c.model.size() != (20, 3) {
            c.settle(&src, LANE);
            assert!(start.elapsed() < Duration::from_secs(10), "no resize");
            std::thread::sleep(Duration::from_millis(1));
        }
        assert_eq!(
            src.calls(LANE).last(),
            Some(&MockCall::Resize(PaneSize::new(20, 3)))
        );
        let rows = c.screen(&src, LANE);
        assert_eq!(rows, vec!["line 9", "line 10", MOCK_PROMPT]);
    }

    #[test]
    fn pushed_bytes_reach_the_stream_as_given_and_lanes_are_lru_ordered() {
        let src = MockSource::new();
        let mut a = open(&src, "proj/alpha", 30, 5);
        let _b = open(&src, "proj/bravo", 30, 5);
        src.push_bytes("proj/alpha", b"\x1b[1;1Hhi");
        assert!(a.screen(&src, "proj/alpha")[0].starts_with("hi"));
        assert_eq!(src.lanes(), vec!["proj/alpha", "proj/bravo"]);
        src.touch("proj/alpha");
        assert_eq!(src.lanes(), vec!["proj/bravo", "proj/alpha"]);
    }

    // A gated open reports nothing itself: the pane runs the gate.
    #[test]
    fn a_gated_open_hands_back_the_gate_and_reports_no_ready() {
        let src = MockSource::new();
        let timing = GateTiming::default();
        src.gate_next_open(LANE, 3, timing);
        let c = open(&src, LANE, 30, 5);
        assert_eq!(c.h.readiness(), Readiness::Gate { n: 3, timing });
        assert!(c.events().is_empty());
        src.close(LANE);
        drop(c);
        let c = open(&src, LANE, 30, 5);
        assert_eq!(c.h.readiness(), Readiness::Reported, "only the next open");
    }

    #[test]
    fn a_held_ready_comes_only_when_sent() {
        let src = MockSource::new();
        src.hold_ready(LANE);
        let c = open(&src, LANE, 30, 5);
        assert!(!c.events().contains(&PaneEvent::Ready));
        src.send_ready(LANE);
        assert_eq!(c.events(), vec![PaneEvent::Ready]);
        // Only the next open was held.
        src.close(LANE);
        drop(c);
        let c = open(&src, LANE, 30, 5);
        assert!(c.events().contains(&PaneEvent::Ready));
    }

    // The cursor a Snapshot places sits after the prompt, however the lines above
    // it are measured: colour escapes take no cells, and a wide glyph takes two.
    #[test]
    fn the_snapshot_cursor_counts_cells_not_characters() {
        let src = MockSource::new();
        // Eight cells of text in green: 17 characters, but one row at 10 columns.
        src.set_script(
            LANE,
            MockScript {
                lines: vec![format!("\x1b[32m{}\x1b[0m", "a".repeat(8))],
                prompt: ">".into(),
            },
        );
        let mut c = open(&src, LANE, 10, 5);
        let rows = c.screen(&src, LANE);
        assert_eq!(rows[..2], ["aaaaaaaa".to_string(), ">".into()]);
        assert_eq!(
            c.model.cursor(),
            (1, 1),
            "after the prompt, not a row below"
        );
        // Five wide glyphs are ten cells: two rows at 8 columns (another lane: the
        // mock keeps a lane's screen across a close).
        let wide = "proj/wide";
        src.set_script(
            wide,
            MockScript {
                lines: vec!["\u{65e5}\u{672c}\u{8a9e}\u{65e5}\u{672c}".into()],
                prompt: ">".into(),
            },
        );
        let mut c = open(&src, wide, 8, 5);
        let rows = c.screen(&src, wide);
        assert_eq!(rows[2], ">");
        assert_eq!(
            c.model.cursor(),
            (2, 1),
            "after the prompt, not a row above"
        );
    }

    // Escape strings take no cells (an OSC 8 link shows only its text), a tab jumps to
    // its stop, and a wide glyph with one cell left moves whole to the next row.
    #[test]
    fn rows_are_measured_as_the_terminal_shows_them() {
        let rows = |line: &str, cols| {
            display_rows(line, cols)
                .into_iter()
                .map(|(_, used)| used)
                .collect::<Vec<_>>()
        };
        let link = "\x1b]8;;https://example.com/a/long/path\x1b\\link\x1b]8;;\x1b\\";
        assert_eq!(rows(link, 20), [4]);
        assert_eq!(rows("\x1b]0;a title\x07ok", 20), [2]);
        assert_eq!(rows("\u{9b}1;32mgo\u{9b}0m", 20), [2]);
        assert_eq!(rows("\x1bPq#0;2\x1b\\x", 20), [1]);
        assert_eq!(rows("a\tb", 16), [9]);
        assert_eq!(rows("a\tbbbbbbbbbbbb", 16), [16, 4]);
        // Five wide glyphs at 7 columns: three fill six cells, the fourth moves on.
        assert_eq!(rows(&"\u{65e5}".repeat(5), 7), [6, 4]);
        assert_eq!(rows("", 7), [0]);
        assert_eq!(rows("abcdefg", 7), [7]);
    }

    // Wide glyphs typed into the input line: a fresh open's Snapshot puts the cursor
    // after the one that wrapped onto the second row.
    #[test]
    fn wide_input_places_the_snapshot_cursor_across_the_wrap() {
        let src = MockSource::new();
        prompt_only(&src, ">");
        let mut c = open(&src, LANE, 10, 6);
        // ">" plus four wide glyphs is 9 cells; the fifth wraps.
        c.send("\u{65e5}\u{672c}\u{8a9e}\u{65e5}\u{672c}".as_bytes());
        assert_eq!(c.screen(&src, LANE)[1], "\u{672c}");
        drop(c);
        src.close(LANE);
        let mut c = open(&src, LANE, 10, 6);
        c.screen(&src, LANE);
        assert_eq!(c.model.cursor(), (1, 2));
    }

    // Running a line of wide glyphs erases every row the input took before the output
    // and the next prompt: nothing of the old input line is left behind.
    #[test]
    fn running_wide_input_erases_all_its_rows() {
        let src = MockSource::new();
        prompt_only(&src, ">");
        let mut c = open(&src, LANE, 12, 8);
        // ">echo " is 6 cells, then four wide glyphs: 14 cells over two rows.
        c.send("echo \u{65e5}\u{672c}\u{8a9e}\u{65e5}".as_bytes());
        c.send(b"\r");
        let rows = c.screen(&src, LANE);
        assert_eq!(
            rows[..4],
            [
                ">echo \u{65e5}\u{672c}\u{8a9e}".to_string(),
                "\u{65e5}".into(),
                "\u{65e5}\u{672c}\u{8a9e}\u{65e5}".into(),
                ">".into()
            ],
            "{rows:?}"
        );
    }

    // A line that fills its row leaves the cursor there until the next
    // character wraps it; a backspace rewrites the input line in place.
    #[test]
    fn the_cursor_wraps_with_the_next_character_and_a_backspace_rewrites_the_line() {
        let src = MockSource::new();
        prompt_only(&src, ">");
        let mut c = open(&src, LANE, 4, 4);
        c.send(b"abc");
        let rows = c.screen(&src, LANE);
        assert_eq!(rows[0], ">abc");
        assert_eq!(c.model.cursor(), (0, 3), "waiting to wrap");
        c.send(b"d");
        assert_eq!(c.screen(&src, LANE)[..2], [">abc".to_string(), "d".into()]);
        assert_eq!(c.model.cursor(), (1, 1));
        c.send(b"\x7f\x7f");
        assert_eq!(
            c.screen(&src, LANE)[..2],
            [">ab".to_string(), String::new()]
        );
        assert_eq!(c.model.cursor(), (0, 3));
        assert_eq!(c.model.history_len(), 0);
    }

    // The model's own rows are what search reads: a wrapped line is one line,
    // and a jump to the target offset shows the hit on the row it maps to.
    #[test]
    fn a_wrapped_line_in_history_is_searchable_and_reached_by_the_target_offset() {
        use keitora_term::history_search::{
            find_in_lines, target_offset, SearchFlags, SearchLines,
        };
        let src = MockSource::new();
        let mut lines: Vec<String> = (1..=30).map(|i| format!("line {i}")).collect();
        // Three rows at 12 columns; the hit is on the middle one.
        lines[9] = format!("{}b needle bbbtail", "a".repeat(12));
        src.set_script(
            LANE,
            MockScript {
                lines: lines.clone(),
                prompt: ">".into(),
            },
        );
        let (cols, rows) = (12u16, 5u16);
        let mut c = open(&src, LANE, cols, rows);
        c.settle(&src, LANE);
        let read = SearchLines::read(&c.model);
        let found = find_in_lines(read.lines(), "needle", SearchFlags::default());
        assert_eq!(found.matches.len(), 1);
        let hit = found.matches[0];
        assert_eq!(read.lines()[hit.line], lines[9]);
        let cells = read.locate(&c.model, hit).unwrap();
        assert_eq!(cells.start.1, 2, "on the wrapped line's second row");
        let total = c.model.total_rows();
        let offset = target_offset(cells.start.0, total, usize::from(rows));
        assert_eq!(c.model.scroll_display(offset as i32), offset as i32);
        let row = cells.start.0 - c.model.view_top();
        let shown = view_text(&c.model);
        assert_eq!(shown[row], "b needle bbb");
    }

    // Output while the model's view is scrolled back leaves it on the same
    // text: the offset grows by the display rows written.
    #[test]
    fn output_while_the_model_is_scrolled_back_leaves_its_view_in_place() {
        let src = MockSource::new();
        src.set_script(LANE, MockScript::numbered(20));
        let mut c = open(&src, LANE, 10, 5);
        c.model.scroll_display(3);
        let before = view_text(&c.model);
        // A 25-character line is three rows at 10 columns.
        let long = "x".repeat(25);
        src.push_output(LANE, &[long.as_str(), "short"]);
        c.settle(&src, LANE);
        assert_eq!(c.model.display_offset(), 3 + 4);
        assert_eq!(view_text(&c.model), before, "the same text stays on view");
        c.model.scroll_to_live();
        // The prompt takes two rows at 10 columns.
        assert_eq!(
            c.screen(&src, LANE)[..3],
            ["xxxxxxxxxx".to_string(), "xxxxx".into(), "short".into()]
        );
    }

    // An app's modes go out as their bytes, once each.
    #[test]
    fn app_modes_go_out_as_their_bytes() {
        let src = MockSource::new();
        src.set_script(LANE, MockScript::numbered(20));
        let mut c = open(&src, LANE, 30, 5);
        assert!(!c.model.app_owns_scroll());
        let at = src.stream_offset(LANE).unwrap();
        src.set_app_mode(LANE, true, false);
        assert_eq!(
            src.stream_offset(LANE),
            Some(at + b"\x1b[?1049h".len() as u64)
        );
        c.settle(&src, LANE);
        assert!(c.model.alt_screen());
        // Mouse reporting alone owns it too; leaving both gives it back.
        src.set_app_mode(LANE, false, true);
        c.settle(&src, LANE);
        assert!(c.model.app_owns_scroll() && !c.model.alt_screen());
        src.set_app_mode(LANE, false, false);
        c.settle(&src, LANE);
        assert!(!c.model.app_owns_scroll());
        // Setting the same mode again sends nothing.
        let at = src.stream_offset(LANE).unwrap();
        src.set_app_mode(LANE, false, false);
        assert_eq!(src.stream_offset(LANE), Some(at));
    }

    #[test]
    fn a_counted_for_loop_echoes_each_number() {
        assert_eq!(
            for_echo("for /l %i in (1,2,5) do @echo row %i").unwrap(),
            vec!["row 1", "row 3", "row 5"]
        );
        assert_eq!(
            for_echo("for /l %i in (3,1,2) do @echo x").unwrap(),
            Vec::<String>::new()
        );
        assert_eq!(for_echo("for /l %i in (1,0,2) do @echo x"), None);
        assert_eq!(for_echo("for /l %i in (1,1) do @echo x"), None);
        assert_eq!(for_echo("echo hi"), None);
        let mut t = Term::new(&MockScript::default(), PaneSize::new(40, 6));
        t.type_text("echo A^B & for /l %i in (1,1,2) do @echo n%i\r");
        let tail: Vec<&str> = t
            .history
            .iter()
            .rev()
            .take(3)
            .rev()
            .map(String::as_str)
            .collect();
        assert_eq!(tail, ["AB", "n1", "n2"]);
    }
}
