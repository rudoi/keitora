# 007 — S1b: the tee, out-of-band events and the Snapshot

**Sequential.** After 006; before 008. Rules: `000-prompt.md`.

## Goal

`StreamTee` mirrors every VT mutation into ordered stream items under the pane's single `core` guard, and a
subscribing client gets a Snapshot at offset N followed by bytes from exactly N. This is the stage where
"no byte missed, none repeated" becomes a tested property.

## Prerequisites

- 006 committed on `keitora-stream`.
- If 005's findings say any S1 detail changes (the formatter-extras question, `mode_get` for modes 6, 7
  and 25, the Snapshot window), apply that here; `02-fork-stream-mode.md` is amended **in the plan** first
  and committed as a `plan(perf)` commit if the doc is wrong.

## Implementation

Follow `02-fork-stream-mode.md`:
1. **D4:** new `src/pane/stream.rs` with `StreamTee`, `StreamSubscriber` and the three operations;
   the `stream: StreamTee` field on `GhosttyPaneCore`; push per slice in
   `write_pty_bytes_with_ordered_responses` at the three `terminal.write` sites; the host-theme writers
   (`write_host_terminal_theme_selective`, `write_host_terminal_theme`, `write_host_default_color`)
   return the bytes they wrote and their callers push them; `stream_subscribe`, `stream_unsubscribe`,
   `stream_resnapshot` and the plumbing in order (`GhosttyPaneTerminal`, `PaneTerminal`, `PaneRuntime`,
   `TerminalRuntime`). The subscriber's lane in this stage is a minimal bounded sink with the same
   `try_push` contract; 008 swaps in the real writer lane (keep the trait narrow so only the type
   changes).
2. **D5:** every row of the out-of-band table (rows 1-9), including the `debug_assert!` that seeds run
   before any subscriber, and the "re-grep the mutators" step: run
   `git grep -n "terminal\.write(\|\.resize(\|\.mode_set(\|\.set_default_palette(\|\.set_color_scheme(\|\.clear_screen("`
   under `src/pane` and account for each hit in the commit's tests or in a code comment on why it is
   viewport-only.
3. **D6:** `Terminal::read_ansi_snapshot(history_rows)` in `crates/ghostty-vt/src/lib.rs`, the extras
   switched on as specified (cursor off), the halving retry and `SnapshotTooLarge`, alternate-screen
   handling with `primary_omitted`, and `StreamStateRecord` filled from the table. Add tests to the
   ghostty-vt crate for the formatter variant itself (scroll region and tab stops replay into an
   identical grid, resolving the doc's open question).
   The cell budget (`history_rows = min(window, budget_rows)`, the screen always whole) and "History
   window and chunks": `evicted_rows` and `history_epoch` in the tee, `Terminal::read_ansi_rows`,
   `stream_history_chunk` and its main-loop arm, eviction clamping, the alternate-screen empty chunk.
4. Modified-file license headers (see 009 for the exact line); add them to every file this stage edits.
5. Tests, from `02-fork-stream-mode.md`, Tests, in `src/pane/terminal.rs`:
   `stream_snapshot_then_bytes_is_continuous_under_concurrent_writes`,
   `stream_events_are_ordered_with_bytes` (one assertion per D5 row),
   `stream_alt_screen_snapshot_sets_primary_omitted_and_resnapshots_on_exit`,
   `stream_snapshot_respects_size_cap_and_ends_with_snapshot_too_large`,
   `stream_snapshot_history_fits_cell_budget`, `stream_history_chunk_reads_rows_above_before_row`,
   `stream_history_chunk_after_eviction_is_clamped_or_empty`,
   `stream_history_epoch_bumps_on_resize_and_invalidate`,
   `stream_grid_checksum_matches_server_at_offset` (corpus with resize, theme change and OSC 110), and the
   headless test `stream_connect_subscribes_after_resize_and_sends_snapshot_first`.

## Validation

In `D:/repos/keitora-herdr-stream`, after the tasklist check, `$env:ZIG` set:
```powershell
$t = "$env:LOCALAPPDATA\keitora-gpui-poc\herdr-build\target-stream"
cargo test --locked -j 4 -p herdr --bin herdr pane::terminal --target-dir $t
cargo test --locked -j 4 -p herdr --bin herdr pane::stream --target-dir $t
cargo test --locked -j 4 -p ghostty-vt --target-dir $t
cargo test --locked -j 4 -p herdr --bin herdr server::headless --target-dir $t
cargo build --release --locked -j 4 --target-dir $t
```
Expected: all pass, including the checksum test and the concurrency test run **at least 20 times** in a
loop (`for ($i=0;$i -lt 20;$i++){ cargo test ... stream_snapshot_then_bytes ... }`) with no flake. With no
subscribers, `push_bytes` allocates nothing (asserted by a test that checks the subscriber list is empty
and only `offset` moved). No `herdr` run.

## Commit

```
feat(stream): tee pane output into ordered bytes and events with a replayable snapshot

Co-Authored-By: Claude Opus 5.5 <noreply@anthropic.com>
```
