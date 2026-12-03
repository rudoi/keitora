# 0086 / 04 — S3 and S4: the GPUI pane switch

Part of `plans/0086-terminal-latency-ceiling.md`. **Blocked until 0085b merges into `gpui-poc`**: S3 starts
only after that merge, and S4 follows S3. Consumes `keitora-stream` ([03](03-stream-client.md)) and the
fork's stream mode ([02](02-fork-stream-mode.md)). The engine used by the pane follows the S0 verdict
([01](01-prototype.md)). GPUI paths are relative to `gpui/`. Line numbers below were checked against the
0085b branch head (`D:/repos/keitora`, branch `llm/andrew/keitora/0085b-gpui-selection-links-search`) and
**will drift** when 0085b merges: re-find each symbol by name first, and treat the line number as a hint.

**Labels:** **[V]** = verified in code, with file:line; **[I]** = inference; **[M]** = measured.

## Facts this design rests on

- There are four feed entry points in the GPUI pane [V]:
  1. the attach snapshot: `Feed::Bytes` built in `attach` (`app/src/focus/pane.rs:795-800`);
  2. live frames: `on_events` (`pane.rs:843-862`), which calls the same `Pane::feed` (`pane.rs:914-918`,
     `TermModel::apply_parts` / `adopt_size`);
  3. a hidden second model, `shadow`, in `forward` (`terminal/src/source/scratch.rs:570-615`), which
     watches for the ready marker and then lets `PaneEvent::Ready` through;
  4. the mock source (`terminal/src/source/mock.rs`), which emits `PaneEvent::Frame`.

  (The proposal's older cites `pane.rs:755`, `pane.rs:809-811` and `scratch.rs:571-604` are stale
  against the 0085b head; use the ones above.)
- herdr owns scrollback today, and 0085b is built on it: `scrolling_history: 0`
  (`terminal/src/model.rs:179`). Wheel/page keys send `terminal.scroll` (`pane.rs:1255-1345`, via
  `scroll_next_frame` and `scroll_now`, `control.rs:227-250`). Live tail polls `pane get` offsets
  (`LiveTail::poll`, `terminal/src/live_tail.rs:132`; the pane calls it near `pane.rs:1408`). Selection
  uses own-scroll accounting (`terminal/src/selection.rs`: `frame_origin`, `pending_own`;
  `terminal/src/selection_text.rs:230` `align_shift`) [V].
- The GPUI model already drops every alacritty event: `Term<VoidListener>` (`model.rs:9` import, `:171`
  field). That must stay so and be tested [V].
- `TermModel` already implements `RowReader` over the whole grid, history first
  (`terminal/src/rows.rs:110`, `total_lines`, `reader_line`), and `RowReader::wrapped` reads alacritty's
  wrap flags [V]. Selection copy, search highlight cells (`history_search::match_cells_on`, `:211`) and
  link detection already consume `&dyn RowReader`, so they work on local history without change.
- Cursor hold is server-only today. It applies on Windows only (`CURSOR_POSITION_SETTLE_ENABLED =
  cfg!(windows)`, fork `src/pane/terminal.rs:45`; the logic is `CursorPositionSettleState` in fork
  `src/pane/cursor.rs`): hold 20 ms (`CURSOR_POSITION_SETTLE`, `cursor.rs:5`) for small steps, 100 ms
  (`CURSOR_POSITION_MAX_HOLD`, `cursor.rs:6`) for a jump (a row change, or more than 2 columns,
  `is_jump`) or a hidden candidate. A byte client sees every intermediate ConPTY cursor move, so it must
  port this [V].
- alacritty's history is configured by `alacritty_terminal::term::Config::scrolling_history: usize`
  (`alacritty_terminal-0.26.0/src/term/mod.rs:336`, default `10000` at `:359`). The alternate screen's
  grid has no history (`inactive_grid` is built with `0`, `:416`). Storage grows as output arrives, so an
  idle pane costs its screen, not the cap [I: from `Grid::new`, confirm with a memory sample in S3].

## S3: the feed switch

### One entry point

- `TermModel` implements `keitora_stream::Screen` (`reset`, `feed`, `event`; [03](03-stream-client.md)).
  It is fed **only** by `ByteStream::pump(&mut self.model)`, called from the pane's wake handler. The
  four feed sites above are deleted, and so are `Feed`, `Pane::feed`'s two arms and the `Frame`-based
  `TermModel::apply`, `apply_parts` and `adopt_size`.
- `TermModel::reset(&Snapshot)`: `term.reset_state()`, a fresh `Processor`, then replay the Snapshot (its
  format is fixed by 02 and the S0 engine verdict), clear `display_offset` to 0. `feed(bytes)` is
  `parser.advance`. `event(&StreamEvent)` applies each event exactly as 02 defines it (a resize calls
  `TermModel::resize`; a theme or palette event sets the model's `Palette`; clear and replay events are
  bytes fed to the parser). The pane adds `version += 1` and the selection hook after each `pump` that
  returns `Changed`.
- The pane owns the `ByteStream` (one per shown pane). The pane's `Session` states
  (`Opening` / attached / `Closed`) map onto `connect` (immediately attached; failures come through
  `pump`) and `Pump::Ended(reason)`: `TakenOver`, `PaneExited`, `PaneGone` and `Detached` end the session
  (today's `PaneEvent::Closed` paths, each with its own banner text); `Incompatible(msg)` and
  `Unreachable` show a banner with `msg` or a reconnect hint and offer the existing retry.
- **Input.** Keystrokes and pastes both go through `ByteStream::send(Out::Input(..))` on its own writer
  lane, which keeps their relative order. This **changes** the old plan line "paste unchanged
  (`terminal.input`)": the fork's stream mode writes input to the PTY verbatim and no longer re-wraps
  pastes per the pane's bracketed-paste mode (02 item 7). So the pane composes the paste itself: sanitise
  with `paste::sanitize` (`terminal/src/paste.rs:44`), refuse when the bracketed length is over
  `PASTE_LIMIT` (1 MiB, `paste.rs:23`; reuse `paste_block` and `local_paste_refusal`), and **bracket only when
  the model reports bracketed-paste mode**: add `TermModel::bracketed_paste()` reading
  `TermMode::BRACKETED_PASTE`; when off, send the sanitised payload without markers. A pane test covers
  bracketed on, bracketed off, an embedded `ESC[201~` stripped, and an oversize refusal.
  Any key or paste that is sent also scrolls the view to live (the job of herdr's `scroll_reset`, 02 item 7).
- **Resize.** The pane calls `send(Out::Resize(size))` where it sent `terminal.resize` before; the grid
  size it paints is the model's, which changes only on `StreamEvent::Resize`. Add `impl From<PaneSize> for
  keitora_stream::Size`.

### Ready detection on the pane's own model

The hidden second model is deleted. The Scratch pane's ready gate moves into the pane (or a small
`ReadyGate` struct next to `scratch.rs`'s helpers that the pane drives). It keeps today's behaviour and
constants: after attach, send `CMD_SWITCH`, then `gate_cmd(n)` at `GateTiming.first` and `.second`, fail
with `PaneEvent::Failed`/the "did not reach its prompt" reason at `GateTiming.deadline`, and report `Ready`
when `TermModel::find_output_row(&gate_marker(n))` (`model.rs:310`) finds the marker; then send
`CLEAR_AFTER_GATE`. Input goes through `ByteStream::send`, replacing `type_into`. The gate is checked after
every `pump` that returns `Changed` and by a timer for the two gate times and the deadline.
`source/scratch.rs`'s `forward` shrinks to forwarding only what is still herdr-owned (see Unchanged).

### Scrollback becomes the client's

- `TermModel::new` sets `Config { scrolling_history: 10_000, .. }`. **Decision:** 10 000 lines, alacritty's own
  default (see Facts), per pane; it is a `const SCROLLBACK_LINES: usize = 10_000` in `model.rs`.
- `build_snapshot` (`model.rs:360`) renders at the grid's `display_offset`: row `r` of the viewport reads
  `grid[Line(r as i32 - display_offset as i32)]`, the cursor is drawn only when `display_offset == 0`, and
  the damage-based row reuse in `snapshot_update` (`model.rs:337`) is skipped (a full rebuild) whenever
  `display_offset != 0` or it changed since the previous snapshot. Verify at implementation that
  `Term::scroll_display` marks the term damaged; if it does not, force the full rebuild explicitly.
- New output while scrolled back leaves the view where it is (alacritty advances `display_offset` as lines
  scroll in); input and `scroll to live` reset it to 0.
- New `TermModel` methods: `scroll_display(delta_lines: i32)` (positive = toward history, calls
  `term.scroll_display(Scroll::Delta(n))`), `scroll_to_live()` (`Scroll::Bottom`), `scrolled_back() -> bool`
  (`display_offset > 0`, drives the "live" pill), `history_len()`.
- Wrap flags are real (alacritty's `WRAPLINE`), so copy-rejoin and links across wrapped rows need no fill
  heuristics for new output.
- **History from before attach (both engines).** The default `VtReplay` Snapshot (02, D6) is ANSI for
  the most recent rows of the history window followed by the screen, plus a state record. `reset` builds
  a fresh model at the Snapshot size and feeds that ANSI through the parser, so the recent rows scroll up
  into local history the way real output would, and then applies the state record (cursor, modes,
  palette). This works the same for engine (a) and (b). Wrap flags in the replayed rows are only as good
  as herdr's formatter output (02, D6, unwrap off). The old `pane read --source recent` seeding is
  replaced by this replay, which carries modes and colors that `pane read` loses.
- **The history window is a setting.** `terminal.snapshot_history_rows`, default **500**, clamped to
  `0..=10_000`, passed to `ByteStream::connect` (03). This branch has no GPUI settings model (the
  settings button opens `UiStub::OpenSettings`), so the pane reads it as a config value once at pane open;
  a change applies to panes opened afterwards. When a settings model lands, the value moves there
  unchanged. The setting sets how much history arrives, never how long one lock-held build stalls the
  pane: the server bounds every build by its cell budget (02, D6), and the rows of the window that do not
  fit the Snapshot arrive as chunks right after it (03, "History window"), at any pane size, including
  tall portrait panes.
- **The archive.** Rows that arrive as history chunks go into a read-only **archive** that the pane owns
  next to the `TermModel`: `HistoryArchive { epoch: u32, first_row: u64, oldest_row: u64, rows:
  VecDeque<ArchivedRow> }`, where an `ArchivedRow` holds styled cells and the wrap flag, parsed once from
  the chunk's ANSI by a scratch alacritty `Term` sized to the chunk's columns (the model's own parser is
  never fed archive rows, so the live model is never replayed for them). `Screen::history` appends a
  chunk above the archive's current top (chunks arrive newest first) and drops it if its epoch is stale.
  `reset` and a `Resize` event clear the archive (the row numbering changed, 02, D6); the stream refills
  it. The archive is capped at the window plus what scroll-to-top fetched, at most 10 000 rows beyond
  the window [I: memory, sampled with S3's memory check]; past the cap the oldest rows are dropped.
  - **Rendering and scroll.** The archive sits directly above the model's own history. The pane's
    scroll position counts rows over archive plus model: `display_offset` beyond `history_len()` reads
    archive rows; `build_snapshot` takes viewport rows from the archive for those lines (full rebuild,
    no cursor, like any scrolled-back frame). `scroll_display`, `scroll_to_live` and `scrolled_back`
    work over the combined height; output arriving still leaves the view where it is.
  - **One row reader.** Selection, search, copy and link detection read archive and model through one
    `RowReader`, `PaneRows { archive, model }`: rows `0..archive.len()` are archive rows, then the model's
    rows (history first, then screen), with `wrapped` from each source, so a logical line that starts in
    the archive and ends in the model joins across the seam. Selection points are absolute rows in that
    combined space; prepending a chunk shifts them by the chunk's row count in the same update.
  - **Model history overflow.** When new output pushes rows out of the model's own scrollback
    (`SCROLLBACK_LINES`), those rows are lost locally; the archive does not absorb them (it only holds
    rows older than the Snapshot). The model's cap is far above the window, so this only matters for
    very long sessions, which can scroll-fetch them again only after the next `reset` [I].
- **History beyond the window, fetched lazily (user decision).** When the user scrolls to the top of the
  archive (or a search runs past it) and `oldest_row` is not reached, the pane sends
  `ByteStream::send(Out::FetchHistory { before_row: archive.first_row, rows: 500 })` (the server clamps
  `rows` to its cell budget). The chunk lands above the archive through `Screen::history` and the view
  stays where it is (prepending rows above the view does not move it). There is no deeper Snapshot and no
  `reset` for this. It lands in S4.

### Wheel, page keys and app-owned scroll

`on_scroll` (`pane.rs:1255`) keeps its guards (Ctrl+wheel ignored, `input_allowed`, no metrics) and its
`wheel_scroll(..)` step (`pane_keys.rs:47`), then routes by the model's mode, first match wins (the
same order alacritty uses):

1. **Mouse reporting on** (`TermMode::MOUSE_MODE`: any of the click, drag or motion bits): send one mouse
   report per scrolled line to the PTY. Button 64 = wheel up, 65 = wheel down; add 4 for Shift, 8 for Alt;
   Ctrl+wheel never reaches here. Encoding by the active mode: if `TermMode::SGR_MOUSE`, `ESC [ < b ; col ; row M`
   (1-based cell); else X10: `ESC [ M` then three bytes `32+b`, `32+col`, `32+row` (1-based), and with
   `TermMode::UTF8_MOUSE` the two coordinates are UTF-8 encoded instead; an X10 coordinate that does not
   fit (over 222 without UTF8) drops that report.
2. **Alternate screen and DECSET 1007** (`TermMode::ALT_SCREEN` and `TermMode::ALTERNATE_SCROLL`, no
   mouse mode): send one arrow key per line, `ESC O A` / `ESC O B` when `TermMode::APP_CURSOR` is on, else
   `ESC [ A` / `ESC [ B`.
3. **Otherwise**: local scroll with `TermModel::scroll_display`. (On the alternate screen with neither mode
   this is a harmless no-op: that screen has no history.)

Page keys (`page_scroll`, `pane.rs:1340`, size `page_scroll_lines`) and End (`is_scroll_to_live_key`) always
scroll locally: Page up/down = `scroll_display(+/- page_scroll_lines(rows))`, End = `scroll_to_live()`; when
the model is on the alternate screen, Page up/down are sent to the app as the keys (`ESC [ 5 ~`, `ESC [ 6 ~`)
because the alternate screen has no history to move through. Add the routing as a pure function in
`terminal/src/wheel.rs`: `route_wheel(mode: TermMode, dir, lines, col, row, mods) -> WheelRoute { Pty(Vec<u8>),
Local(i32), None }`, with unit tests for each branch, both mouse encodings, and the UTF8 overflow drop.

### Windows cursor hold

- **Where:** a new `terminal/src/cursor_hold.rs`, `#[cfg(windows)]`-gated at the module declaration; on
  other platforms the model reports the true cursor. It is a line-for-line port of fork
  `src/pane/cursor.rs`'s `CursorPositionSettleState` (`observe`, `reported_cursor`, `pending`,
  `render_delay`, `candidate_hold`, `is_jump`), with the same constants: `SETTLE = 20 ms` for a small step,
  `MAX_HOLD = 100 ms` for a jump or a hidden candidate. Port the fork's unit tests in the same file
  (`cursor.rs` ~lines 340-520) with the same expectations, replacing `Instant` by an injected `now`.
- **Fast path:** if a `feed` chunk consists only of printable bytes (no byte below `0x20` and not `0x7F`, so no
  ESC, CR or LF) and the cursor ends on the same row it was reported on, at a larger column, the held cursor
  is settled immediately to the true cursor (`observe` is skipped). This is plain typing echo. The ConPTY
  echo wrapping `ESC[r;cH<ch>ESC[r;c+1H` contains ESC, so it takes the hold path; S3 measures flicker for
  it against the bundled ConPTY and tunes only if flicker shows (the constants stay).
- **Wake request:** after each `pump`, the pane asks `TermModel::cursor_hold_deadline() -> Option<Instant>`;
  when `Some`, it schedules one timer (`cx.background_executor().timer`, replacing any earlier one) that
  notifies the pane at the deadline so it repaints with the settled cursor. No polling.
- `TermModel::cursor()` and the snapshot's `CursorSnap` return the held cursor; selection and links keep
  using grid coordinates, never the held cursor.

### No replies and no effects from the client parser

- `Term<VoidListener>` stays (`model.rs:171`). OSC 52, title, bell and cwd remain herdr's, read through its
  API.
- **Test** (`terminal/tests/no_replies.rs`): feed DSR (`ESC[6n`), DA (`ESC[c`), XTVERSION, a kitty keyboard
  query, OSC 52 with a `?` query, OSC 10/11 queries, a title set, and BEL through a `ByteStream` over
  `MemPort`, pumping them into a `TermModel`; assert `MemServer::input()` (everything the client sent)
  is empty afterwards. A second assertion: a compile-time check that the field type is exactly
  `Term<VoidListener>` (a `fn _assert(_: &Term<VoidListener>)` call on `model.term()`).

### As built in 012 (what 013 and 014 start from)

- **Feed.** `TerminalPane::service` (wake) pumps `ByteStream::pump(&mut self.model)`; each `Changed`
  pump runs `model_changed` (version, selection resize, `ScrollSeam::on_frame` once per pump, the
  observers, the live-tail note) and then the ready gate. Left-over work re-arms the wake channel.
  The source's own events (`PaneEvent::{Ready, Evicted}`, nothing else is left) are drained before a
  `Pump::Ended` is acted on, so an eviction is never read as an ended session.
- **`reset`** applies the state record's DEC modes (never 47/1047/1049), cursor shape, position and
  visibility through a separate parser; the record's palette and default colours, and the
  `DefaultPalette`/`ColorScheme` events, are **not** applied (the pane's terminal theme owns them).
  `Screen::history` is a no-op; the pane connects with `history_rows = 0` until the archive lands.
- **ConPTY modes.** `?9001h` (win32-input-mode) is ignored by alacritty and the key encoder never
  switches to it; `?1004h` is recorded in the Term's modes but the pane sends no focus reports.
- **Stream ends.** `pane_status::stream_end` maps each `EndReason` to `Ended` (taken over, exited,
  gone, detached) or `SpawnFailed` (incompatible, unreachable; the overlay's restart retries), with
  one overlay line per reason.
- **Scroll is transitional.** `ScratchIo::scroll` returns `SourceError::Unsupported` (no control
  child may take control: it would end the stream), so wheel/page/search jumps do nothing on real
  panes until 013; the mock still emulates herdr's viewport by pushing repaints, which keeps the
  seam, live-tail and search tests meaningful until 013/014 delete them.
- **Sources.** `ScratchSource` only creates the pane and returns `StreamTarget { port, pane:
  terminal_id }` behind `OwnedPort` (refuses a terminal this run does not own) and
  `Readiness::Gate`; the port comes from `status server --json`'s socket (`ServerPorts`) or, for the
  isolated mode, the client socket the guards checked (`FixedPorts`). `--terminals isolated-patched`
  defaults to the fork's `target-stream\release\keitora-herdr.exe`. `--terminals scratch` against a
  stock live server ends each pane with `Incompatible` until S5.
- **Mock.** `MockSource` is a scripted shell behind one `MemServer` per fresh terminal; its port
  wraps `MemPort` to type input and repaint on resize, and `inputs`/`stream_offset` let app tests
  wait for the stream threads (`Rig::catch_up`; the rigs call `allow_parking`).

### As built in 013 (what 014 starts from)

- **Model.** `SCROLLBACK_LINES = 10_000`; `display_offset`, `scrolled_back`, `history_len`,
  `scroll_display(delta) -> moved`, `scroll_to_live() -> moved`. `GridSnapshot.view` records the offset a
  snapshot was built at; `snapshot_update` reuses rows only when both it and `prev` are at offset 0.
  `Term::scroll_display` does mark the term fully damaged (tested). `hyperlink_at` reads view rows;
  `row_text`, `char_at`, `find_output_row` and `cursor()` still read the live screen (the gate and the
  drives rely on that). **Deviation:** `cursor()` stays the grid cursor; only the snapshot's `CursorSnap`
  is the held one.
- **Row readers.** `impl RowReader for TermModel` is the whole grid, history first (as planned for
  `PaneRows`); `TermModel::viewport()` is a `RowReader` over the rows on view (its row 0 is never
  wrapped). The pane's selection, links and search highlight read `viewport()` until `PaneRows` lands.
- **Selection.** Points are still view-relative (`from_bottom` + `offset`), but the own-scroll accounting
  is gone: `before_scroll(view)` / `scrolled(view, moved)` shift exactly, `output_arrived()` clears.
  `align_shift`, `FrameOrigin`, `FrameOutcome`, `note_own_scroll`, `expire_own_scrolls` and the bounded
  drag are deleted. 014 still makes points absolute and stops output from clearing.
- **Deleted already:** `scroll_seam.rs`, `live_tail.rs` (the pill is `model.scrolled_back()`),
  `ScrollQueue`, `MAX_SCROLL_LINES`, the pane's `send_scroll`/`scroll_by`/`return_to_live`/tail timers,
  the mock's scroll emulation and its `fail_next_scroll*` hooks. **Kept:** `PaneIo::scroll`,
  `scroll_offset`, `ScrollRequest` and `control.rs`'s `terminal.scroll` writer (the scratch tests use
  them as owned-pane probes); nothing in the pane calls them. `read_history` is kept: search still reads
  herdr's text and jumps the local view by `target_offset`. On the mock the two agree row for row; on a
  real pane the local history only starts at attach (`history_rows = 0`), so a jump past it clamps and
  may highlight nothing until 014 searches `PaneRows`.
- **Wheel and keys.** `terminal/src/wheel.rs` (`route_wheel`, `page_key_bytes`). Wheel bytes to the app
  go straight down the stream without `typed()` or a scroll to live; Shift+Page on the alternate screen
  goes through the normal key path. No per-frame batching (local scrolls are cheap).
- **Cursor hold.** `terminal/src/cursor_hold.rs` (`#[cfg(windows)]`), `TermModel::enable_cursor_hold(clock)`
  (the pane passes its executor's clock in `reset_model`), `cursor_hold_deadline()`; the pane's
  `tasks.cursor_hold` timer bumps the version at the deadline. Not checked on a non-Windows target
  (none installed). Flicker tuning against real ConPTY echo is owed to the live smoke.
- **Mock.** The shell writes linearly (echo, erase-and-rewrite of the input line, CRLF-ended lines,
  `cls` = `ESC[2J ESC[3J ESC[H`), so output scrolls into the model's history; a resize writes nothing
  (the model reflows). `MemServer::set_cursor` puts the cursor in the Snapshot's state record (the mock
  calls it after every write and resize); a toy record at 0,0 would otherwise override the replay's
  cursor and the hold would read the correction as a jump.
- **Memory** (`terminal/tests/scrollback_memory.rs`, counting allocator, 4 models): idle 200x50
  2.5 MiB/pane (screen plus vte's 2 MiB sync buffer), full 120x40 30.2 MiB/pane, full 200x50
  48.8 MiB/pane. The cap was kept. Each `apply_synthetic` still builds a fresh `Processor`, which
  allocates that 2 MiB buffer per mode event or state record.

### As built in 014 (what the quality pass and review start from)

- **Archive.** `terminal/src/archive.rs`: `HistoryArchive` (epoch, `first_row`, `oldest_row`,
  rows as alacritty `Row<Cell>` parsed by a scratch `Term` per chunk, cap = window + 10 000,
  `fill_left` for the stream's own fill, one pending fetch; the quality pass made it a plain row
  store, with fill, epoch and the fetch in flight owned by the stream only). **Deviation:** it lives inside
  `TermModel` (not beside it in the pane), because `pump` feeds one `Screen` and the snapshot
  builder reads archive rows; and `PaneRows` is `TermModel`'s own `RowReader` (archive,
  history, screen) rather than a wrapper type. `TermModel::{total_rows, view_top, at_top,
  take_row_shift (None / Down(n) / Renumbered), next_history_fetch, history_fetch_sent}` (quality
  pass: the last two became `wants_older_history`);
  `display_offset`/`scroll_display`/`scroll_to_live` run over archive plus history; output
  while the view is inside the archive keeps it there. The alternate screen hides the archive;
  switching screens or a cleared history (`ESC[3J`, seen as the Term's history shrinking)
  renumbers rows.
- **Resize.** **Deviation:** the plan says "the stream refills it"; the stream (010) drops
  its fill on `Resize` and the client cannot know the new numbering, so the archive stays
  empty (no fetch) until the next Snapshot. **Review fix:** the stream asks for that Snapshot
  once the resize is confirmed and no newer size is pending (03, "History window"); the model
  resets from it and the archive fills again.
- **Setting.** `terminal.snapshot_history_rows` is a key in the app's state file
  (`StateFile::load_snapshot_history_rows`, clamped by `archive::snapshot_history_rows_from_stored`),
  read in `pane_for` into `PaneConfig.history_rows`, passed to `ByteStream::connect` and
  `TermModel::with_history_window`.
- **Lazy fetch.** The pane's `scroll_view` sends `Out::FetchHistory` (quality pass: the idempotent
  `Out::FetchOlder`) when a scroll up reaches
  the top; a search step older past the oldest hit sends one and stays (`step_target`); a
  jump to a hit at the top fetches through `scroll_view` too.
- **Selection.** `SelPoint { row, x }` absolute; `set_view_top`, `shift`, `select_span`
  (search highlights across a wrap); the kept-row map, `before_scroll`/`scrolled`,
  `output_arrived`, `KEPT_CAP` are gone. Output never clears; reset (renumbered rows),
  resize and typing do.
- **Search.** `history_search::SearchLines::read(&TermModel)` (logical lines joined by wrap
  flags, row start offsets, `locate` to exact cells); rows are read by
  `TermModel::row_text_cells` (no per-cell allocation). Search runs synchronously; the
  debounce stays. `history_lines`, `history_line_spans`, `pad_to_screen`, `row_in_viewport`,
  `nearest_match`, `HISTORY_LINES`, `HitsError::Unavailable` are deleted.
- **Deleted:** `PaneIo::{scroll, scroll_offset, read_history}` and the handle's wrappers,
  `ScrollRequest`, `ScrollSource`, `control::{scroll_line, scroll_payload, WHEEL_SPLIT_MAX}`,
  `Controller::scroll`, the scratch source's `ReadPool`/`READERS` (`ScratchIo` is a unit
  struct now), the mock's `read_history`/`set_history_unpadded`/`MockCall::Scroll`, the
  drive's `history_format` step. `ScrollDirection` stays (page keys).
- **Parser reuse.** State records and mode events go straight to the Term's `Handler`; no
  `Processor` (2 MiB buffer) is built for them (tested with the counting allocator).
- **Memory.** Full archive: 29.3 MiB at 120 columns, 48.6 MiB at 200 (plus the model's
  30.2 / 48.8 MiB); caps kept for review.
- **Known limits** (`gpui/FRICTION.md`): a soft wrap at a chunk boundary is not rejoined.
  **Review fix:** absolute rows no longer drift at the model's cap. The Term keeps 1 000 rows
  of slack past `SCROLLBACK_LINES` while a feed is parsed and the model trims back after it,
  counting the rows that went: `take_row_shift` reports `RowShift::Up(n)` (those rows plus the
  archive, which goes until the next Snapshot since it no longer abuts the history; a view
  inside it moves to the history's top), the pane moves its selection up with its text
  (`SelectionModel::shift_up`, dropped when its text went), and a feed past the slack reports
  `Renumbered`.
- **Review fixes (terminal and pane).** A reset places the state record's cursor on the grid
  directly after the modes, so origin mode (DECOM) with a scroll region no longer offsets it.
  While the left button is held, output that moves the view carries the drag's head onto the
  text under the pointer.
- **Terminal/app quality pass.** No Frames fallback: `control.rs` is deleted (`ScrollDirection`
  lives in `wheel.rs`), as are `ScratchGuard`'s controller, `job::assign`, `PaneIo`/`ScratchIo`
  (`PaneHandle::with_detach`, set by the mock only) and `SourceError::{Unsupported, Detached,
  Ended}`. `PaneSize` is `keitora_stream::Size`; `StreamPorts` is a boxed fn (`server_ports`,
  `fixed_ports`). The cursor hold sits behind `cursor_hold::CursorReporter` (`PassThrough`, or
  `Held` on Windows, chosen in `enable_cursor_hold`); the module builds on every target.
  Archive rows are stored without trailing default cells (full archive 28.1 MiB at 120
  columns, 47.4 MiB at 200) and the archive has a `generation`; `SearchLines::reread` keeps
  the lines read from an unchanged archive. The mock still reports `Readiness::Reported`
  (kept: putting every mock pane through the gate's `cls` would wipe its scripted screen).
  The isolated mode's switches and default binary are `FORK_SERVER_VARS`,
  `fork_server_vars`, `default_fork_bin`.

### Unchanged

Agent status, transcript readers, drive/send/wait, launch and update pane reads, persistence/resume.
(`terminal.input` and `terminal.resize` through the control child are no longer used by a stream pane, see
Input and Resize above.) The Tauri app keeps Frames over the stock path; the fork serves both modes.

Keitora's own UI hop (formerly W5) is re-measured here, with history enabled.

## S4: selection, search and live tail on local history

Runs after S3.

- **Selection** keeps `SelectionModel` press, drag, release, `range`, `copy_text` and `RowReader`-based
  text and wrap logic (`selection.rs`, `selection_text.rs` apart from the items below). Points become
  absolute rows over archive plus model (`PaneRows`, "The archive"; archive first, then the model's
  history, the same row space as `RowReader::cells`), so a selection stays on
  its text while the view scrolls and while output scrolls. Output arriving never clears a selection;
  only a resize, `reset` or typing does (`SelectionModel::typed`, `:365`).
- **Search** (`history_search.rs`): `find_in_lines`, `Match`, `MatchResult`, `target_offset`, `step_index`,
  `reanchor_index` and `match_cells_on` carry over. The source of lines changes from
  `read_history` text (`history_lines`, `:64`) to the archive and model rows through `PaneRows`: build one string per logical line by
  joining a row and the rows after it while `RowReader::wrapped` is true, keeping each row's start offset to
  map a `Match` back to `(row, col)`. Jumping to a match calls `scroll_display` with `target_offset`.
  Searching alt-screen content is unsupported (that screen has no history); the existing
  `app_owns_scroll` check (`history_search.rs:79`) stays as the guard.
- **Live tail:** the "live" pill is `TermModel::scrolled_back()`; clicking it, End, or sending input calls
  `scroll_to_live()`. No `pane get` polling.

## What gets deleted, simplified and kept

Everything in this table is checked against the 0085b head. "Delete" means the symbol and its tests go.

| Item | Where | Action |
|---|---|---|
| own-scroll accounting | `SelectionModel::pending_own`, `pending_own_scrolls`, `FrameOrigin`, `FrameOutcome`, `frame_origin` (`selection.rs:109-125, 559`), `after_frame` handling in `pane.rs` | delete |
| `align_shift` | `selection_text.rs:230`, its tests (`:644-689`) | delete. `shift_selection` stays: `selection.rs:464` also uses it, with a zero shift, to clamp a range |
| `frame_origin` | `selection.rs:115`, test `selection/tests.rs:337` | delete |
| `read_history` | `source/mod.rs:158` (trait), `:255` (handle), `source/mock.rs:686` and its tests (`:954-1147`), the scratch source's implementation | delete |
| `terminal.scroll` path | `control.rs` `scroll_line`, `scroll_payload`, `scroll` (`:227-250, 408`) and their tests, `ScrollRequest` and `PaneSource::scroll` (`source/mod.rs:154`) | delete once nothing calls them |
| live-tail polling | `LiveTail::poll`, `answer`, `QueryTicket`, the poll/timer code in `pane.rs` (near `:1408`) | delete; keep a pill flag only |
| `ScrollQueue` | `pane_keys.rs:72-130` and tests (`:247-289`); `MAX_SCROLL_LINES` (`live_tail.rs:22`) if unused | delete; keep `wheel_scroll`, `page_scroll_lines`, `page_scroll_direction`, `is_scroll_to_live_key` |
| seq/gap/superseded | `control.rs:116-119` `superseded` and its test (`:798-804`), the batch logic in `pane.rs:841-862` (`on_events`), `Feed::SizeOnly` | delete |
| the hidden second model | `source/scratch.rs:570-615` (`shadow`) | delete; gate moves to the pane |
| the other feed sites | `Feed`, `Pane::feed` arms, `TermModel::apply/apply_parts/adopt_size`, the mock's `PaneEvent::Frame` emission | delete; the mock source becomes a `MemServer` script (bytes in, same scenario API) |
| `RowReader` and its logic | `rows.rs`, `selection.rs` press/drag/copy, `selection_text.rs` row/segment/wrap helpers, `history_search.rs` find/step/target, `terminal_links.rs` | **carry over unchanged** (they read `&dyn RowReader`) |
| `Palette`, `build_snapshot` | `model.rs` | simplified: render at `display_offset`, drop the damage reuse when scrolled back |
| `keys.rs`, `paste.rs`, `terminal_paste.rs` | | carry over; paste is composed as in Input above |

## Risks specific to this workstream

- **Engines diverge (alacritty vs libghostty).** S0 measures it; engine (b) removes it
  ([01](01-prototype.md)).
- **0085b work that partly goes unused.** Own-scroll accounting and `read_history` are replaced in S4. The
  `RowReader`-based logic carries over.
- **Memory.** 10 000 lines per pane is a cap, not an allocation [I]; S3 takes a memory sample with several
  busy panes and lowers `SCROLLBACK_LINES` if it matters.
- **Pre-attach history arrives in steps.** The Snapshot carries at most the history window that fits the
  cell budget; the rest of the window and anything older arrive as chunks into the archive. See "History
  from before attach" and "The archive".

## Open points

- Needs 02: the exact `StreamEvent` variants and how clear/replay are expressed, and that the server
  writes input verbatim (this document relies on both).
- S3 verifies: whether `scroll_display` damages the term; the Windows cursor-hold fast path against real
  ConPTY echo; the held-cursor interaction with `Resize` (settle immediately on resize).
