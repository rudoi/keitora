# 008 — S1c: the writer lane, overflow and resync, input bypass, ownership

**Sequential.** After 007; before 009. Rules: `000-prompt.md`.

## Goal

A stream client gets its bytes through a dedicated, bounded writer lane that never blocks the PTY reader;
overflow drops the queue and produces a fresh Snapshot; input goes straight to the PTY writer without
touching the main loop; resize and ownership behave as a Controller's.

## Prerequisites

- 007 committed on `keitora-stream`.

## Implementation

Follow `02-fork-stream-mode.md`:
1. **D7:** `ClientStreamWriter`, the `stream` lane in `ClientWriterQueueState`, `ClientWriteItem::Stream`
   and `StreamResyncNeeded`, `try_push_stream` (budget, coalescing, never blocks), `mark_overflowed`,
   `push_snapshot`, `reset_with_snapshot`, `recv()` priority (control, ordered render, stream, render slot),
   `client_writer_loop` framing and 64 KiB burst merge, and the constructor updates (handshake,
   `test_paused`, `test_channel`, the test helper). Replace 007's minimal sink with this lane. Constants
   `STREAM_LANE_MAX_BYTES` and the coalescing sizes as written; record the final values in the commit body
   only if 005's findings changed them.
2. **D8:** overflow flags the subscriber, the writer thread nudges `ServerEvent::StreamResync`, the main
   loop calls `stream_resnapshot`; a client `StreamSnapshotRequest` takes the same path.
3. **D9:** `StreamInputSlot` and `StreamInput` (`PaneRuntime::stream_input_handle()`), the read loop's
   `Input` arm routing to the slot, bracketed-paste handling without `scroll_reset`, the slot cleared
   before `StreamEnded` on removal and takeover; the `ClientResize` branch for `TerminalStream` (updates
   sizes, resizes the runtime, returns `false`); the `terminal_attach_owners` entry so the idle alt-screen
   read path sees stream owners.
4. Tests from `02-fork-stream-mode.md`, Tests: in `client_transport.rs`
   `stream_lane_is_separate_from_render_slot_and_control`,
   `stream_lane_overflow_marks_resync_and_drops_queue`,
   `stream_lane_coalesces_contiguous_bytes_and_keeps_offsets`,
   `read_loop_routes_stream_input_to_slot_without_main_loop`, `read_loop_stream_snapshot_request_emits_resync`;
   in `headless/tests/mod.rs` `stream_resize_resizes_runtime_without_render`,
   `stream_input_does_not_scroll_reset_the_runtime`, plus an overflow test that a pane flooded past the
   budget ends with the client receiving a Snapshot at a non-contiguous offset and then contiguous bytes.
   Add a test that an evicted stream client cannot type into the pane (the slot is empty when
   `StreamEnded` is queued).
5. License headers on every file edited here.

## Validation

In `D:/repos/keitora-herdr-stream`, after the tasklist check, `$env:ZIG` set:
```powershell
$t = "$env:LOCALAPPDATA\keitora-gpui-poc\herdr-build\target-stream"
cargo test --locked -j 4 -p herdr --bin herdr server::client_transport --target-dir $t
cargo test --locked -j 4 -p herdr --bin herdr server::headless --target-dir $t
cargo test --locked -j 4 -p herdr --bin herdr pane --target-dir $t
cargo build --release --locked -j 4 --target-dir $t
```
Expected: all pass, the lane tests loop-run 20 times without a flake, no new warnings. Then the broader
fork lib suite once, if the machine is quiet: `cargo test --locked -j 4 -p herdr --bin herdr --target-dir $t` (still not
the `tests/` integration binaries). If that is too heavy, state which filters ran. No `herdr` run.

## Commit

```
feat(stream): give each stream client a bounded writer lane, resync on overflow and bypass the main loop for input

Co-Authored-By: Claude Opus 5.5 <noreply@anthropic.com>
```
