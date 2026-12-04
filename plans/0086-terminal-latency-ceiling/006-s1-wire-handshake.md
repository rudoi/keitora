# 006 — S1a: stream wire variants, `TerminalStream` mode, handshake

**Sequential.** Requires a **go** from 005. After 005; before 007. Rules: `000-prompt.md`.

## Goal

The fork accepts a stream hello, answers `Welcome { encoding: ByteStream }`, and registers a
`TerminalStream` client that owns the Pane (Controller) and receives `StreamEnded` when it must go. The
tee, Snapshot and lane come in 007 and 008; here a stream client connects, is registered and cleanly
removed, and the stock paths are provably unchanged.

## Prerequisites

- 005's verdict is `go`. If the engine verdict is (b), still proceed: the payload this stage needs is
  engine-independent.
- Worktree `D:/repos/keitora-herdr-stream`, branch `keitora-stream` from `keitora` (`000-prompt.md`,
  Branches). Build rules from `000-prompt.md`; `--target-dir ...\target-stream`.

## Implementation

Follow `02-fork-stream-mode.md`, in this scope (search by symbol name: line numbers drift):
1. **D1:** append `ClientMessage::TerminalStreamHello` (21), `StreamSnapshotRequest` (22) and
   `StreamHistoryRequest` (23), `ServerMessage::StreamSnapshot`, `StreamBytes`, `StreamEvent`,
   `StreamEnded`, `StreamHistoryChunk` (21-25), the types
   `StreamEvent`, `StreamEndReason`, `StreamSnapshotReason`, `StreamSnapshot`, `StreamSnapshotPayload`,
   `StreamStateRecord` (fields as D6's table) in `src/protocol/wire.rs`; `RenderEncoding::ByteStream`;
   update the two freeze comments; the constants `STREAM_HISTORY_ROWS_MAX` (10 000),
   `STREAM_HISTORY_CHUNK_ROWS_MAX` (500), `STREAM_SNAPSHOT_CELL_BUDGET` (150 000),
   `STREAM_SNAPSHOT_MAX_BYTES`. `PROTOCOL_VERSION` stays 22.
   The compile-forced edits: `ClientRenderState::new`, the stock client's `ServerMessage` ignore arm.
2. **D2:** `ClientConnectionMode::TerminalStream` and `ClientConnection.stream`, with every row of the
   D2 site table (`terminal_stream_client_ids`, `render.rs` `stream_host_mouse_capture_mode` /
   `pty_render_targets` / render loop, `remove_client`, `remove_client_and_resize_if_needed`,
   `send_terminal_stream_detach_shutdown`, `shutdown_terminal_stream_clients`, `ClientResize` branch,
   `ignore_client_event_during_handoff`, the handoff `ClientConnected` patterns), `ServerEvent::
   ClientStreamConnected`, `StreamResync` and `StreamHistory`.
3. **D3:** the handshake arm (`HelloKind`), `client_read_loop_with_endpoint_controls` taking
   `stream_input`, the new `ServerEvent` arm in order (steps 1-9; steps that need later pieces call into
   stubs marked `todo` **only if** they are unreachable until 007/008; prefer a minimal real
   implementation: subscribe and input slot are completed in 007/008), `evict_terminal_owner` shared with
   the attach path (D3 step 4), D10 (`start_pending_agent_resume_for_terminal` before subscribe).
   Input and resize behavior (D9) is 008.
4. Tests as listed in `02-fork-stream-mode.md`, Tests, for this scope: the wire tests (tags, round
   trips, `legacy_variants_decode_unchanged_after_stream_append`, `stock_style_decoder_rejects_unknown_
   stream_tag_cleanly`), the `client_transport` handshake test
   (`handshake_negotiates_byte_stream_encoding`), `read_loop_ignores_duplicate_stream_hello`,
   `render_targets_excludes_terminal_stream_clients`, and in `headless/tests/mod.rs`
   `stream_takeover_replaces_attach_controller_and_vice_versa`,
   `stream_disconnect_clears_ownership_locks_and_subscription`,
   `stream_pane_removal_sends_stream_ended`, `stream_pane_is_not_a_render_target_for_pty_output`,
   `stream_connect_resumes_pending_agent_before_subscribe`. Tests that need the Snapshot (the others in
   that list) land in 007/008.

## Validation

In `D:/repos/keitora-herdr-stream`, after the tasklist check, with `$env:ZIG` set as in `000-prompt.md`:
```powershell
$t = "$env:LOCALAPPDATA\keitora-gpui-poc\herdr-build\target-stream"
cargo test --locked -j 4 -p herdr --bin herdr protocol::wire --target-dir $t
cargo test --locked -j 4 -p herdr --bin herdr server::client_transport --target-dir $t
cargo test --locked -j 4 -p herdr --bin herdr server::clients --target-dir $t
cargo test --locked -j 4 -p herdr --bin herdr server::headless --target-dir $t
cargo build --release --locked -j 4 --target-dir $t
cargo test --locked -j 4 --no-run --target-dir $t      # compiles the integration tests; do not run them
```
Expected: all pass, **the pre-existing frozen-tag and sha256 digest tests pass unmodified** (this is the
protection of stock clients), build clean. `git diff` on the digest constants is empty. No `herdr` run.

## Commit

In `D:/repos/keitora-herdr-stream`:

```
feat(stream): add the byte stream client mode and its wire messages

Co-Authored-By: Claude Opus 5.5 <noreply@anthropic.com>
```
