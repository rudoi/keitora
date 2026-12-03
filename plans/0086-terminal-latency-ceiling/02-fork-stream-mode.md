# 0086 / 02 — S1: Fork stream mode (production quality)

Part of `plans/0086-terminal-latency-ceiling.md`. Can start after S0 ([01](01-prototype.md)). Touches the
fork only (`D:/repos/keitora-herdr`, branch `keitora`, never pushed). The client that consumes this is
[03](03-stream-client.md). The distribution side (rename, bundling) is [05](05-distribution.md). Terms
(Byte stream, Snapshot, Stream offset, Controller, Takeover) are in `GLOSSARY.md`; the decision is in
`docs/adr/0001-keitora-renders-pane-output-over-its-own-herdr-build.md`.

**Labels:** **[V]** = verified in code, with file:line; **[I]** = inference (S0 or the first test settles
it); **[M]** = measured. herdr paths are relative to the fork (v0.9.5 plus the three perf commits). Line
numbers were checked against the fork's HEAD (`1a9da28`); they drift, so search by the symbol name.

This document is written so that an implementer needs no further design choices. Where S0 still decides
something, the default is stated and the switch is named (see *Settled by S0*).

## Facts this design rests on

- Each control client gets only its own terminal, but every full render pass rebuilds every client's
  frame, whichever terminal changed. The identical-frame skip (`render_stream.rs:124`) runs after the
  frame is built, so it saves encode and send, not the render [V].
- A control client connects with `ClientMessage::TerminalHello` (`wire.rs:466`), lands in
  `ClientConnectionMode::TerminalPending` (`headless.rs:1888`), then sends `ControlTerminal`
  (`wire.rs:539`). It has no endpoint control writer: `endpoint_control_writer` is built only for shell
  clients (`client_transport.rs:877`), and `EndpointControl` carries two `String`s [V].
- `check_client_version` demands an exact `PROTOCOL_VERSION` (22) match (`wire.rs:1756-1766`) [V].
- Both wire enums end at `EndpointControl`, tag 20. Their doc comments (`wire.rs:460-462` and
  `1378-1380`) say "variant order is frozen for endpoint generation 1; add behavior through
  `EndpointControl`, not new enum variants". That rule protects the endpoint contract. Appending after
  tag 20 keeps tags 0-20 byte-identical, which is what the frozen-tag tests check (below) [V].
- Wire encoding is `bincode::serde` with `config::standard()` (`wire.rs:1657, 1699`): an enum is its
  variant index as a varint, then the fields in order. Variant indexes below 251 take one byte, so tag 21
  and above are one byte [V]. Framing is `[u32 LE length][payload]`, 2 MiB cap (`MAX_FRAME_SIZE`,
  `wire.rs:24`); the server's read loop allows 32 MiB from clients (`MAX_GRAPHICS_FRAME_SIZE`) [V].
- Wire round-trip tests live in `src/protocol/wire.rs` `mod tests` (starts at 1774):
  `client_message_wire_tags_reflect_current_order` (1957, asserts tags 0-20 of `ClientMessage`),
  `client_shell_server_message_tags_are_frozen` (2720, asserts `ServerMessage` tags 13, 15, 17-20),
  `client_hello_roundtrip` (1869), `endpoint_control_roundtrip` (asserts `[20, 0, 0]`), and sha256
  digests of frozen payloads (`encoded_sha256`, 1858) [V].
- herdr's VT engine is libghostty through `crates/ghostty-vt`. Its formatter can emit palette, modes,
  scrolling region, tabstops, keyboard modes and, per screen, cursor, SGR style, hyperlink, protection,
  kitty keyboard and charsets (`GhosttyFormatterTerminalExtra` and `GhosttyFormatterScreenExtra`,
  `bindings.rs:3452-3534`). herdr's wrapper sets **every extra to off** (`ghostty-vt/src/lib.rs:1657-1690`,
  `format_selection`). So today's `pane read` ANSI carries none of that state [V].
- `process_pty_bytes` (`pane/terminal.rs:1353-1489`) holds `core.lock()` for the whole call. The VT writes
  happen in `write_pty_bytes_with_ordered_responses` (1491-1569) at three sites: 1518 and 1525 (segments
  split around OSC 10/11/4 events and C1 XTGETTCAP), and 1556 (the tail). All of `bytes` is written, in
  order [V].
- **One write is not from the PTY.** When a child resets its default fg/bg (OSC 110/111), herdr writes
  the cached host color into its own VT in the middle of the segments: `respond_to_default_color_event`
  (3393) -> `apply_cached_host_default_color` (3498) -> `write_host_terminal_theme_selective`
  (`osc.rs:778`) -> `write_host_default_color` -> `terminal.write` (`osc.rs:810`). A tee that pushes the
  whole `bytes` after the call would miss it [V].
- `PaneRuntime` is `!Sync` (`current_size: Cell`, `pane.rs:1500-1523`), so it stays on the main loop's
  thread. The PTY writer handle is separate and cheap to clone: `PtyIoActorHandle` is `#[derive(Clone)]`
  with `&self` `try_write_user_input` on both platforms (`pty/actor.rs:78-111` for Windows,
  `pty/actor/unix.rs:94-130`) [V].
- Input today: client reader thread -> `mpsc(64)` event channel (`headless.rs:341`) -> main loop
  `ServerEvent::ClientInput` (`headless.rs:2084`) -> `apply_terminal_attach_input`
  (`pane_input.rs:187-200`, takes the core lock for `scroll_reset`) -> `try_send_bytes` -> PTY actor. A
  long render pass on the main loop delays input [V].
- `terminal_attach_owners` (`headless.rs:232`) is also read by the idle alt-screen read path
  (`headless.rs:2777, 2825`), which injects scroll keys into an idle pane. Stream owners must be in it
  [V].
- Live handoff on herdr upgrade is Unix-only (`#[cfg(unix)] pub(crate) mod handoff`,
  `server/mod.rs:12-13`). On Windows, shutdown kills the panes and Keitora's resume restores agents [V].
- Scrollback default: `DEFAULT_SCROLLBACK_LIMIT_BYTES = 10_000_000` (`config.rs:76`) [V].

### Corrections to the earlier draft of this document and the proposal

| Earlier reference | Actual |
|---|---|
| `render_targets` at `clients.rs:502-516` | `clients.rs:502-529`. It already whitelists shell, attach and observe, so a new mode is excluded by default |
| "No version bump for a new kind (`wire.rs:459-463`)" | Those lines are the *endpoint* freeze comment. Our new variants are direct-terminal messages. No bump is needed because tags 0-20 are untouched |
| `process_pty_bytes` `1353-1556` | `1353-1489`; the VT writes are in `1491-1569` and include a non-PTY write (see above) |
| `pane.clear` at `terminal.rs:1798` | `clear_screen` is `1793-1806` (the FFI call is on 1798) |
| `update.rs:25, 684-695` | Manifest URLs are `update.rs:25-26` (right). The self-replace is `install_downloaded_update` (684), `install_windows_update_with_installer` (748). The entry points to disable are `self_update` (2109) and `auto_update` (2348) |
| `terminal_stream_client_ids` (`clients.rs:484`) sounds like it is ours | It is an existing helper that lists attach and observe clients of a terminal (used by `shutdown_terminal_stream_clients`, `headless.rs:1684`). The new mode must be added to it |
| "Hook/CLI compatibility: keep protocol 22" | Correct, but a stock server drops the connection on an unknown hello tag with no reply (`client_transport.rs:688-698`), so the stream client sees EOF, not a version error |

## Decisions

### D1. Wire protocol: appended variants, not `EndpointControl`

`EndpointControl { kind: String, data: String }` is rejected for the stream: bytes would need base64
(+33% and an encode/decode on the hot path, which is what option C removes), and control clients have no
endpoint control writer. We append variants to `ClientMessage` and `ServerMessage`, keep
`PROTOCOL_VERSION` at 22, and add `RenderEncoding::ByteStream`. Update the two freeze comments to say
"direct-terminal stream messages are appended after `EndpointControl`".

All new types go in `src/protocol/wire.rs`, derive `Debug, Clone, PartialEq, Eq, Serialize, Deserialize`
and stay re-exported through `pub use wire::*` (`protocol/mod.rs`).

**`ClientMessage` (client to server), appended in this order:**

| Tag | Variant | Fields |
|---|---|---|
| 21 | `TerminalStreamHello` | `version: u32, target: String, takeover: bool, cols: u16, rows: u16, cell_width_px: u32, cell_height_px: u32, history_rows: u16` |
| 22 | `StreamSnapshotRequest` | `history_rows: u16` (0 = keep the hello's window; any other value replaces it, clamped like the hello's) |
| 23 | `StreamHistoryRequest` | `before_row: u64, rows: u16` (a chunk of older history; D6, "History window and chunks") |

`target` is anything `resolve_terminal_target_id_string` accepts (`headless.rs:1111`: a terminal id,
pane id or agent target). `history_rows` is the client's **history window**: the Keitora setting
`terminal.snapshot_history_rows` (default **500**), which the client clamps to `0..=10_000` and the server
clamps again to `0..=STREAM_HISTORY_ROWS_MAX` (`10_000`) on the hello. The window says how much history
the client wants; it never sets how long one lock-held build takes. That is bounded by cells (D6): the
Snapshot carries as many of the window's rows as fit the cell budget, and the rest of the window arrives
as history chunks.
Stream clients reuse existing messages for the rest: `Input` (tag 1), `Resize` (tag 3), `Detach` (tag 4).
`AttachScroll`, `AttachMouse` and `ClipboardImage` are not used; if sent, the main loop ignores them
(`handle_terminal_attach_scroll`, `headless.rs:1338`, and `handle_terminal_attach_mouse`, `1367`, both `let-else` on `TerminalAttach`).

**`ServerMessage` (server to client), appended in this order:**

| Tag | Variant | Fields |
|---|---|---|
| 21 | `StreamSnapshot(Box<StreamSnapshot>)` | see D6 |
| 22 | `StreamBytes` | `offset: u64, bytes: Vec<u8>` (`offset` = Stream offset of `bytes[0]`) |
| 23 | `StreamEvent` | `offset: u64, event: StreamEvent` (`offset` = the offset of the next byte after the change) |
| 24 | `StreamEnded` | `reason: StreamEndReason` |
| 25 | `StreamHistoryChunk` | `before_row: u64, first_row: u64, oldest_row: u64, history_epoch: u32, rows: u16, ansi: Vec<u8>` (see "History window and chunks") |

```rust
pub enum StreamEvent {                       // append-only
    Resize { cols: u16, rows: u16, cell_width_px: u32, cell_height_px: u32 },
    DefaultPalette { palette: Vec<[u8; 3]> },   // exactly 256 entries: the effective default palette
    ColorScheme { light: Option<bool> },        // None = host appearance unknown
    Mode { mode: u16, enabled: bool },          // DEC private mode set without bytes (seed path)
}
pub enum StreamEndReason {                   // append-only
    TakenOver, PaneExited, PaneNotFound, ServerShutdown, Detached, SnapshotTooLarge,
}
pub enum StreamSnapshotReason { Subscribe, Overflow, Requested, Invalidated }
```

A stream client also treats a plain `ServerShutdown` (live update, quit) as the end of the stream.
`RenderEncoding` (`wire.rs:43`) gets a third variant, `ByteStream`; the stream `Welcome` is
`Welcome { version: 22, encoding: ByteStream, error: None }`. The stream client verifies `encoding ==
ByteStream`, which also detects a fork-versus-stock mix-up.

Compile-forced edits caused by the new variants:
- `ClientRenderState::new` (`render_stream.rs:34-49`): add `RenderEncoding::ByteStream` and treat it like
  `TerminalAnsi` (placeholder, never used because the mode is excluded from rendering).
- The stock client's exhaustive `match` on `ServerMessage` (`client/mod.rs`, arms at 1524-2070): add one
  ignore arm for the four new variants. `client/endpoint/message_policy.rs:20-40` needs nothing (it uses
  `matches!`).
- `client_read_loop_with_endpoint_controls`'s exhaustive `match` on `ClientMessage`
  (`client_transport.rs:1049-1430`): see D3.

Wire tests to add are in *Tests*.

### D2. `ClientConnectionMode::TerminalStream` and every place that matches on the mode

```rust
// src/server/clients.rs:12
pub(crate) enum ClientConnectionMode {
    ClientShell, TerminalPending,
    TerminalAttach { terminal_id: String },
    TerminalObserve { terminal_id: String },
    TerminalStream { terminal_id: String },        // new, last
}
```

`ClientConnection` (`clients.rs:134`) gets one field, `stream: Option<StreamClientState>`:
`StreamClientState { history_rows: u16, input: StreamInputSlot }` (D9). It is `None` for every other mode.

Every use of the mode in the fork (grep `ClientConnectionMode`), and the decision for the new variant.
"Forced" means the compiler rejects the code until it is edited.

| Site | Kind | Decision |
|---|---|---|
| `clients.rs:468` `is_shell_client` | `matches!` | no change; stream is not a shell |
| `clients.rs:484-500` `terminal_stream_client_ids` | `match` with `_` | **include** `TerminalStream`, so pane removal reaches it |
| `clients.rs:502-529` `render_targets` | whitelist filter | **no code change: excluded.** Add a comment and the test. This also drops the `non_shell_target` fallback (`retained_surface.rs:258, 269`, which is built from `render_targets`) |
| `render.rs:128-156` `stream_host_mouse_capture_mode` | forced | `TerminalStream { .. } => None`: the client owns mouse reporting from the Snapshot and bytes |
| `render.rs:251` keyboard-protocol `let-else` | `let-else` | no change: stream clients are not sent `DirectTerminalKeyboardProtocol` |
| `render.rs:372-381` `pty_render_targets` | forced | `TerminalStream { .. } => {}`: **do not** add to `direct_terminal_targets`. A pane only a stream client views then needs no render pass, which is the server-side saving |
| `render.rs:581, 599, 644` | `matches!` | no change |
| `render.rs:757-780` render loop | forced | `TerminalStream { .. } => continue` (unreachable: excluded by `render_targets`) |
| `retained_surface.rs:258, 269` | `matches!` | no change |
| `endpoint_requests.rs:13`, `headless.rs:746, 1628, 2134, 2259, 2283, 2348, 2576, 2599, 3081` | `ClientShell` checks | no change |
| `headless.rs:651-652, 1082-1083` (handoff and drain paths that read `ServerEvent::ClientConnected { writer, .. }`) | `if let` | add `ServerEvent::ClientStreamConnected { writer, .. }` to the same patterns |
| `headless.rs:972` `remove_client` | `if let TerminalAttach` | extend to `TerminalAttach \| TerminalStream`: remove `terminal_attach_owners` and `direct_attach_resize_locks`; for stream also call `runtime.stream_unsubscribe(client_id)` and clear the input slot (D4, D9) |
| `headless.rs:1030` `remove_client_and_resize_if_needed` | `let-else` | extend to `TerminalAttach \| TerminalStream` so the shell tab geometry is restored |
| `headless.rs:1129, 1177` clipboard-image direct target | `matches!`/`let` | no change: `DirectTerminal` image paste stays attach-only (unsupported for stream in v1) |
| `headless.rs:1315, 1349, 1817` | mode assignments | unchanged; the stream handler assigns its own mode (D3) |
| `headless.rs:1338, 1367` attach scroll and mouse | `let-else` | no change (ignored for stream) |
| `headless.rs:1698-1710` `send_terminal_stream_detach_shutdown` | `matches!` | include stream and send `StreamEnded { Detached }` instead of `ServerShutdown` |
| `headless.rs:1684-1696` `shutdown_terminal_stream_clients` | uses `terminal_stream_client_ids` | for a stream client send `StreamEnded { PaneExited }` (callers: `notifications.rs:641, 689`) |
| `headless.rs:2094` `ClientInput` | `let-else TerminalAttach` | no change: stream input never reaches the main loop (D9) |
| `headless.rs:2189-2246` `ClientResize` | `if let` chain | add a `TerminalStream` branch (D9) |
| `headless.rs:2207, 2231` | `if let` | the `Observe \| Pending` branch must not match stream; the new branch is placed before it |
| `headless.rs:2695-2701` `ignore_client_event_during_handoff` | `!matches!` | add `ClientStreamConnected` to the list of events that are *not* ignored, so a stream client connecting during handoff is told to retry |
| `render.rs:581` Unix observe back-pressure | `matches!` | no change |

New `ServerEvent` variants (`client_transport.rs:396`, append last): `ClientStreamConnected { client_id,
target, takeover, cols, rows, cell_width_px, cell_height_px, history_rows, writer: ClientWriter, input:
StreamInputSlot }`, `StreamResync { client_id, history_rows }` and `StreamHistory { client_id, before_row, rows }`
(`history_rows` is the `StreamSnapshotRequest` window, clamped in the read loop; 0 keeps the current
window, and the writer's overflow nudge sends 0).
`handle_server_event_with_render_impact` (`headless.rs:2684`) returns `RenderImpact::None` for all three
(they return `false`).

### D3. Handshake and registration

1. **`handle_client_handshake`** (`client_transport.rs:670`): add an arm
   `ClientMessage::TerminalStreamHello { .. }` next to `TerminalHello` (716). It runs
   `check_client_version`, clamps size with `clamp_terminal_size`, clamps `history_rows`, then follows the
   normal path: send `Welcome { encoding: ByteStream }`, clear the recv timeout, build the writer queue
   and spawn `herdr-client-writer`. It sends `ServerEvent::ClientStreamConnected` (not
   `ClientConnected`) and enters the read loop with `stream_input = Some(slot)`.
   Match arms in the `(client_cols, ..., shell_options)` tuple are already per-hello; add a `Stream`
   marker to that tuple (an enum `HelloKind { Terminal, Shell(opts), Stream(StreamHello) }` is the clean
   form).
2. **`client_read_loop_with_endpoint_controls`** gains a parameter
   `stream_input: Option<&StreamInputSlot>`. Its `ClientMessage::Input` arm, after the existing size
   checks (`MAX_INPUT_PAYLOAD`), does `if let Some(slot) = stream_input { slot.send(data); continue; }`
   before building `ServerEvent::ClientInput` (D9). New arms: `StreamSnapshotRequest` ->
   `ServerEvent::StreamResync { client_id, history_rows }`; `StreamHistoryRequest` -> `ServerEvent::StreamHistory {
   client_id, before_row, rows }` (D6, "History window and chunks"); the duplicate-handshake arm (`1419`) gains
   `ClientMessage::TerminalStreamHello { .. }` (ignored). `Resize` is unchanged; it already clamps and
   emits `ServerEvent::ClientResize`.
3. **`HeadlessServer::handle_server_event`**, new arm for `ClientStreamConnected`, in this order. Every
   failure sends `StreamEnded` on the control lane, removes the client, and returns `false`:
   1. If `handoff_in_progress`: send `ServerShutdown` (same text as the `ClientConnected` arm, `headless.rs:1868`) and return.
   2. Resolve `target` with `resolve_terminal_target_id_string` -> `PaneNotFound` on failure; get
      `real_terminal_id` with `terminal_id_by_string`.
   3. Reject if `pending_alt_screen_reads` has this terminal (same check as `attach_terminal_client`, `headless.rs:1771`).
   4. Ownership, reusing `terminal_attach_owners`. If an owner exists and `!takeover`, refuse: send
      `ServerShutdown { reason: "terminal already has a controller; retry with takeover" }` and remove
      the client. With `takeover`, evict the owner: a stream owner gets `StreamEnded { TakenOver }`, an
      attach owner gets `ServerShutdown { "terminal attach taken over" }` (its existing text), then
      `remove_client_and_resize_if_needed(owner)`. Factor this into `evict_terminal_owner(owner)`; the
      attach path (`headless.rs:1787-1812`) calls it too, so both modes behave the same.
   5. Insert `ClientConnection::new_with_mode(ClientConnectionMode::TerminalStream { terminal_id }, size,
      cell_size, stamp, RenderEncoding::ByteStream, Some(writer))` with `stream = Some(...)`.
      Insert into `terminal_attach_owners` and `direct_attach_resize_locks`.
   6. `self.app.start_pending_agent_resume_for_terminal(&real_terminal_id, rows, cols, true)`
      (`app/agent_resume.rs:179`). It spawns the runtime if none exists and a resume plan is pending, so
      it must run **before** subscribing. If there is still no runtime, send `PaneNotFound` and remove.
   7. `runtime.resize(rows, cols, cell_w, cell_h)`. This emits the resize event only to existing
      subscribers; this client is not one yet.
   8. `runtime.stream_subscribe(client_id, writer.stream.clone(), history_rows)` (D4), then
      `input.set(runtime.stream_input_handle())`.
   9. Return `false` (no render is needed).
4. **`StreamResync { client_id, history_rows }`**: if the client is `TerminalStream`, store a non-zero
   `history_rows` as its new window, find its runtime and call
   `runtime.stream_resnapshot(client_id, reason)`; reason is `Overflow` if the lane flagged overflow,
   else `Requested`/`Invalidated`. Unknown client or runtime: ignore. Return `false`.
5. **`StreamHistory { client_id, before_row, rows }`**: if the client is `TerminalStream`, find its runtime
   and call `runtime.stream_history_chunk(client_id, before_row, rows)` (D6, "History window and
   chunks"). Unknown client or runtime: ignore. Return `false`.

`ServerEvent::ClientDetach` and `ClientDisconnected` already call `remove_client_and_resize_if_needed`.

### D4. The tee

**Structures** (new file `src/pane/stream.rs`, `pub(crate) mod stream;` in `src/pane.rs`; one field added
to `GhosttyPaneCore`, `pane/terminal.rs:198`: `pub stream: StreamTee`):

```rust
pub(crate) struct StreamTee {
    offset: u64,                       // Stream offset of the NEXT byte; starts at 0
    cell_px: (u32, u32),               // last cell size seen by resize()
    evicted_rows: u64,                 // history rows dropped off the top (D6, chunks)
    history_epoch: u32,                // bumped on resize and invalidate_all (D6, chunks)
    subscribers: Vec<StreamSubscriber>,
}
struct StreamSubscriber {
    client_id: u64,
    lane: ClientStreamWriter,          // D7; cloned handle, non-blocking push
    history_rows: u16,                 // the clamped history window (D1)
    needs_snapshot: bool,              // set on overflow or invalidate; pushes skip this subscriber
    primary_omitted: bool,             // snapshot was taken while the alternate screen was active
}
impl StreamTee {
    fn push_bytes(&mut self, bytes: &[u8]);                 // advances `offset` always
    fn push_event(&mut self, event: StreamEvent);           // zero width, carries current `offset`
    fn invalidate_all(&mut self);                           // D5, D8
}
```

**Offset definition.** `offset` is a `u64` count of bytes that have been through `push_bytes` since this
`GhosttyPaneTerminal` was created, i.e. since the pane started in this server process. It counts PTY
bytes **and** synthetic VT writes (resize replay, theme OSC, seed writes), because the client's engine
must see every byte the server's engine saw. Events are zero width. It starts at 0 and does not survive
a server restart or a Unix handoff; the client treats an offset that is not the expected next one as a
gap and resyncs. `push_bytes` with no subscribers only adds to `offset` (no allocation).

**`push_bytes(bytes)` with subscribers:** copy once into `bytes::Bytes`; for each subscriber that is not
`needs_snapshot`, `lane.try_push_bytes(offset, chunk.clone())`. On `Full` (D7): `lane.mark_overflowed()`
(drops queued items), set `needs_snapshot = true`. On `Disconnected`: remove the subscriber. Then
`offset += len`. If `primary_omitted` and `terminal.active_screen()` is now `Primary`, set
`needs_snapshot` and `lane.mark_overflowed()` so a fresh Snapshot (with the primary screen) is sent. It
never blocks and never allocates per subscriber beyond an `Arc` clone.

**Insertion points inside `GhosttyPaneTerminal::process_pty_bytes`** (`terminal.rs:1353`), all under the
one `core` guard, no second lock:
- In `write_pty_bytes_with_ordered_responses` (1491), directly after each of the three
  `core.terminal.write(...)` calls (1518, 1525, 1556): `core.stream.push_bytes(&bytes[a..b])` with the
  same slice. Pushing per slice, not once at the end, preserves order relative to the injected host-color
  write below.
- The injected write: change `write_host_terminal_theme_selective` and `write_host_terminal_theme`
  (`osc.rs:778, 770`) and `write_host_default_color` (~795) to **return the bytes they wrote**
  (`Vec<u8>`). Their callers push them: `apply_cached_host_default_color` (`terminal.rs:3498`) calls
  `core.stream.push_bytes(&written)` right after the write, which is inside the segment loop, hence in
  order. The other callers are in D5.
- A poisoned lock (`terminal.rs:1361`) returns early and tees nothing; unchanged.

**Subscribe** (`GhosttyPaneTerminal::stream_subscribe(client_id, lane, history_rows)`): lock `core`; build
the Snapshot (D6) at `core.stream.offset`; `lane.push_snapshot(..)` (always accepted); push the
`StreamSubscriber`. All in one critical section, so "snapshot at N, then bytes from N" has no gap. If the
Snapshot cannot be built, the caller sends `StreamEnded { SnapshotTooLarge }`.
`stream_unsubscribe(client_id)` removes the entry. `stream_resnapshot(client_id, reason)` locks, builds a
Snapshot, calls `lane.reset_with_snapshot(..)` (D7) and clears `needs_snapshot`.
`stream_history_chunk(client_id, before_row, rows)` locks, builds one chunk (D6) and pushes it to that
subscriber's lane; it never touches `needs_snapshot` or the offset.

**Plumbing, in this order:** `GhosttyPaneTerminal` (the methods above), `PaneTerminal` (`terminal.rs:223`,
thin wrappers like `resize` at 243), `PaneRuntime` (`pane.rs`, near `resize` at 3341: wrappers plus
`stream_input_handle()`), `TerminalRuntime` (`terminal/runtime.rs`, near `try_send_bytes` at 477).

### D5. Out-of-band VT mutations: exact functions and the event for each

Rule: every `core.terminal.write(x)` is mirrored by `core.stream.push_bytes(x)` at the same place; every
other change to VT state that a client's grid or modes could observe emits an event or invalidates. All of
them run under the same `core` guard as the mutation.

| # | Function (`pane/terminal.rs` unless noted) | What changes | Emitted |
|---|---|---|---|
| 1 | `process_pty_bytes` / `write_pty_bytes_with_ordered_responses`, 1518, 1525, 1556 | PTY bytes | `push_bytes(slice)` each |
| 2 | `apply_cached_host_default_color` (3498), reached from `respond_to_default_color_event` on OSC 110/111 | injected OSC 10/11 | `push_bytes(written)` (see D4) |
| 3 | `GhosttyPaneTerminal::resize` (1681-1771) | `core.terminal.resize` (reflow); then a replay write when the bottom is blank (1746) | right after the resize call (~1722): `push_event(Resize { cols, rows, cell_width_px, cell_height_px })` and set `stream.cell_px`; right after the replay `core.terminal.write(ansi)` (1746): `push_bytes(ansi)`. Order is resize, then replay bytes. Sizes are the already-clamped ones (`PaneRuntime::resize`, `pane.rs:3341`, clamps and skips an identical size) |
| 4 | `apply_host_terminal_theme` (1219) | `set_default_palette` (1238), then OSC 10/11 writes via `write_host_terminal_theme_selective` | `push_event(DefaultPalette { palette })` with the 256-entry array it just set, then `push_bytes(written)` |
| 5 | `apply_host_terminal_appearance` (1251) | `set_color_scheme` (1260). No cell change | `push_event(ColorScheme { light })` (informational; the client never answers queries) |
| 6 | `maybe_restore_host_terminal_theme` (1284) -> `restore_host_terminal_theme_if_needed` (`osc.rs:813`) -> `write_host_terminal_theme` | OSC 10/11 writes | `push_bytes(written)`; `restore_...` takes `core`, so it pushes itself |
| 7 | `clear_screen` (1793-1806), via `PaneRuntime::clear_screen` (`pane.rs:3392`) and the `pane.clear` API (`app/api/panes.rs:187`) | `terminal.clear_screen()` has no byte form | `core.stream.invalidate_all()`: every subscriber is marked `needs_snapshot`, its lane cleared, and it receives `StreamSnapshot { reason: Invalidated }` through the resync path (D8) |
| 8 | `seed_history_ansi` (1578), `seed_keyboard_protocol_ansi` (1667), `seed_keyboard_protocol_flags` (1659, via the former) | `terminal.write` | `push_bytes(ansi)` |
| 9 | `seed_handoff_input_state` (1595, Unix only) | one `write(?1049h)`, five `mode_set` calls (DECCKM, bracketed paste, focus, alt scroll, color scheme report), mouse-mode and encoding writes, `>4;2m` | `push_bytes` for each write; `push_event(Mode { mode, enabled })` for each `mode_set` |
| — | `scroll_up`, `scroll_down`, `scroll_reset`, `set_scroll_offset_from_bottom` | viewport only | nothing: the client owns its viewport |
| — | `resize`'s `scroll_viewport_bottom` / `scroll_viewport_delta` | viewport only | nothing |

Seeds (rows 8-9) run in `PaneRuntime` construction (`pane.rs:2545-2555`), before any subscriber can exist.
They still route through the tee so the offset and invariant hold; `StreamTee` has
`debug_assert!(self.subscribers.is_empty())` in a `seed_*`-only helper to catch a future caller that
violates the precondition. The `kitty_keyboard.observe`, `default_color_tracker` and similar trackers are
server-side bookkeeping and need nothing.

A test-only checksum catches anything missed (see *Tests*).

### D6. Snapshot format: `VtReplay` by default

```rust
pub struct StreamSnapshot {
    pub offset: u64,                       // Stream offset this Snapshot is at
    pub reason: StreamSnapshotReason,
    pub cols: u16, pub rows: u16,
    pub payload: StreamSnapshotPayload,
}
pub enum StreamSnapshotPayload {           // append-only
    VtReplay { ansi: Vec<u8>, state: StreamStateRecord },
    // GhosttyState(Vec<u8>) is added only if S0 picks ghostty-vt for the client (see below)
}
```

**Client contract:** reset the model to `cols x rows`; feed `ansi`; then apply `state` as authoritative
(it overrides anything the replay set); then expect `StreamBytes` starting at exactly `offset`.

**`ansi`:** produced by herdr's own libghostty formatter. Add one method to `crates/ghostty-vt/src/lib.rs`,
`Terminal::read_ansi_snapshot(history_rows: usize) -> Result<Vec<u8>, Error>`, next to
`read_ansi_screen` (1609), reusing `read_formatted_selection`/`format_selection` (1626, 1657) with a
variant that sets extras instead of `Default::default()`:
`palette`, `modes`, `scrolling_region`, `tabstops`, `keyboard`, `screen.style`, `screen.hyperlink`,
`screen.protection`, `screen.kitty_keyboard`, `screen.charsets` all `true`; `screen.cursor` **false**
(the cursor is in the record, because a selection-relative CUP is unverified) and `pwd` false; `emit =
Vt`, `unwrap = true` (preserve wrap flags: with `false` the formatter ends every row with CRLF, so
soft wraps become hard; S1 verified), `trim = false`. Selection: screen-coordinate rows
`start..=total_rows-1` over all columns, where `start = total_rows.saturating_sub(rows + history_rows)`
(for the alternate screen the formula is the same and yields at most `rows`). It formats the **active
screen only**. S1 findings [V, tested in `ghostty-vt/src/snapshot_tests.rs`]: the formatter omits trailing
blank rows, so the builder pads them as CRLFs, placed before the post-content extras (scrolling region,
pen) by formatting those separately on the blank last row; with autowrap off it formats with mode 7
briefly on (a plain flag) so wrapped rows replay, and the client restores the mode from `state`.
**Cell budget.** The caller passes `history_rows = min(window, budget_rows)`, where `window` is the
subscriber's history window (D1) and `budget_rows = STREAM_SNAPSHOT_CELL_BUDGET.saturating_sub(cols *
rows) / cols`, with `STREAM_SNAPSHOT_CELL_BUDGET = 150_000` cells (about 4.5 ms at the ≈30 ns per cell S0
measured; 01, "Revision: 500-row window"). The screen is always sent in full, even when it alone exceeds
the budget (then `history_rows` is 0). At the default window of 500 every measured size fits: 80x24,
200x60 and 120x150 allow 1851, 690 and 1100 history rows. The rows of the window that did not fit are
delivered as history chunks ("History window and chunks" below), each one its own lock-held build under
the same budget.
If the output still exceeds `STREAM_SNAPSHOT_MAX_BYTES = 1_500_000` (below the 2 MiB frame cap), halve
`history_rows` and retry down to 0; if even 0 does not fit, end the stream with `SnapshotTooLarge`.

**History window and chunks.** Older history is read in chunks, never by a deeper Snapshot.
- **Row numbering.** `before_row`, `first_row` and `oldest_row` are **absolute history row indexes**: 0 is
  the first row that ever scrolled into this pane's history, and each later row is one more. The tee
  keeps `evicted_rows: u64`, the rows the scrollback cap has dropped off the top; the oldest retained row
  is `oldest_row = evicted_rows`, and screen-coordinate row `y` (0 = top of retained history) is absolute
  row `evicted_rows + y`. [V, S1] ghostty-vt has no pruned-row counter; the tee keeps a tracked
  grid ref (`Terminal::track_screen_row`) near the active top and counts how far it moves up (pruning
  moves it up by exactly the rows removed; a pruned anchor reports no value, which invalidates
  subscribers into a new epoch). With zero scrollback nothing is numbered.
- **Epoch.** A resize (reflow rewraps history) or `invalidate_all` renumbers history, so the tee bumps
  `history_epoch: u32` at both; every Snapshot state record and chunk carries it, and the client discards
  a chunk whose epoch is not the one of its latest Snapshot or `Resize` event.
- **Request.** `StreamHistoryRequest { before_row, rows }` asks for the rows just above `before_row`.
  `rows` is clamped to `chunk_rows = min(STREAM_HISTORY_CHUNK_ROWS_MAX, STREAM_SNAPSHOT_CELL_BUDGET /
  cols)` with `STREAM_HISTORY_CHUNK_ROWS_MAX = 500` (at 200 columns, 500 rows; at 400 columns, 375). The
  read loop turns it into `ServerEvent::StreamHistory { client_id, before_row, rows }`; the main loop
  calls `runtime.stream_history_chunk(client_id, before_row, rows)`, which locks `core`, formats the
  range with the same formatter (`Terminal::read_ansi_rows(first, count)`, a sibling of
  `read_ansi_snapshot` with every extra off: history rows need only cells, styles, hyperlinks and wrap
  flags), and pushes `StreamHistoryChunk` to the subscriber's lane like a Snapshot (always accepted; at
  most one chunk is outstanding per client, because the client sends the next request only after the
  previous chunk arrives, 03). S1: a chunk over `STREAM_SNAPSHOT_MAX_BYTES` keeps the half nearest
  `before_row` (halving until it fits), so it never exceeds the frame cap.
- **Reply.** `StreamHistoryChunk { before_row, first_row, oldest_row, history_epoch, rows, ansi }` holds
  the rows `first_row..before_row` (`rows` of them), oldest first. Each chunk is an **independent read**:
  it is not tied to the Stream offset, carries no offset, and does not reset anything; the client puts it
  in its archive (04). Rows that scroll into history while the client fetches only extend the range
  below `before_row`, which the client already holds.
- **Eviction.** If some requested rows were evicted, `first_row` is clamped up to `oldest_row` and fewer
  rows come back; if `before_row <= oldest_row`, the chunk is empty (`rows = 0`). Either way the client
  learns from `oldest_row` that history ends there and stops asking. Rows the client already archived
  stay valid after the server evicts them (history rows never change within an epoch).
- **Primary only.** While the alternate screen is active the chunk is empty (`rows = 0`, the formatter
  cannot read the primary's history); the client asks again after the Snapshot that D4 forces on return
  to the primary screen.

**Alternate screen.** The formatter cannot emit the primary screen while the alternate is active. In that
case the replay is the alternate screen and `state.alternate_screen = true`,
`state.primary_omitted = true`; the subscriber records `primary_omitted`, and D4 forces a fresh Snapshot
when the pane returns to the primary screen. Result: the client never shows a blank primary screen after
an app exits.

**`state: StreamStateRecord`** and where each field comes from (all read under the same `core` lock):

| Field | Type | Source |
|---|---|---|
| `cols`, `rows` | `u16` | `core.terminal.cols()`, `rows()` (`ghostty-vt/src/lib.rs:1748, 1752`) |
| `cell_width_px`, `cell_height_px` | `u32` | `width_px() / cols`, `height_px() / rows` of the terminal (S1: no `cell_px` field in the tee) |
| `alternate_screen`, `primary_omitted` | `bool` | `core.terminal.active_screen()` (1222) |
| `cursor_x`, `cursor_y` | `u16` | `core.terminal.cursor_x()`, `cursor_y()`: active-area coordinates, which is what the replay rebuilds (S1: the render cursor is viewport-relative and `None` while the server viewport is scrolled) |
| `cursor_visible`, `cursor_blinking` | `bool` | the same `RenderCursor` |
| `cursor_style` | `u8` (DECSCUSR 0-6) | `decscusr_cursor_shape(visual_style, blinking)` (`terminal.rs:120`); not the override-gated `TerminalCursorState.shape` |
| `modes` | `Vec<(u16, bool)>` | `core.terminal.mode_get(m)` (lib 1176) for `STREAM_SNAPSHOT_MODES = [1, 6, 7, 9, 25, 1000, 1002, 1003, 1004, 1005, 1006, 1007, 1016, 2004, 2026, 2027, 2031]`; a mode `mode_get` rejects is omitted [I: numbers 6, 7, 25 not in the crate's `MODE_*` constants, S0 confirms `mode_get` accepts them] |
| `kitty_keyboard_flags` | `u8` | `core.terminal.kitty_keyboard_flags()` (lib 1201) |
| `modify_other_keys` | `bool` | `core.terminal.modify_other_keys_enabled()` (lib 1218) |
| `default_fg`, `default_bg` | `Option<[u8;3]>` | `effective_foreground_color()`, `effective_background_color()` (S1: `render_state.colors()` has no `None`) |
| `cursor_color` | `Option<[u8;3]>` | `cursor_color_query_color(core)` (`terminal.rs:3448`) |
| `palette` | `Vec<[u8;3]>` (256) | `render_state.colors().palette` (effective palette, includes OSC 4 edits) |
| `history_first_row`, `oldest_row` | `u64` | absolute index of the Snapshot's first history row (`evicted_rows + start`), and `core.stream.evicted_rows` ("History window and chunks") |
| `history_epoch` | `u32` | `core.stream.history_epoch` |
| `history_rows_sent`, `window_rows` | `u16` | the history rows this Snapshot carries (after the cell budget), and the subscriber's clamped history window; the client fetches the difference in chunks |

Scroll region, tab stops, charsets, the current SGR pen, hyperlink state and protection come only from the
formatter extras. [V, S1] libghostty emits those extras with a selection set (replay test with a scroll
region, tab stops, palette and pen). Original question: whether libghostty emits those extras when a selection is set: S0 verifies it with a
test that diffs a replayed grid against the source grid, including a non-default scroll region and tab
stops. If it does not, the fallback is `state` plus a second formatter call with no selection but bounded
to the screen, which needs no other change.

**`GhosttyState` (opaque libghostty-vt state blob)** is a possible second payload only if S0 chooses
ghostty-vt for the client; it is not specified here and not built in S1.

### D7. The writer lane

Add to `src/server/client_transport.rs`, as a third lane distinct from the droppable render slot
(`render: Option<Vec<u8>>`) and from the unbounded control queue (`control: VecDeque`):

- `ClientWriter` (line 122) gains `pub(crate) stream: ClientStreamWriter` (a handle built like
  `ClientControlWriter`, with `writer_handle!` so `senders` counts it). Constructors to update: the
  handshake (`859`), `test_paused` (136), `test_channel` (164), and the test helper at 1536.
- `ClientWriterQueueState` (274) gains `stream: VecDeque<StreamLaneItem>`, `stream_bytes: usize`,
  `stream_overflowed: bool`, `stream_resync_requested: bool`.
  `StreamLaneItem = Snapshot(StreamSnapshot) | Bytes { offset, bytes: Bytes } | Event { offset, event } |
  HistoryChunk(..)` (chunks are queued like a Snapshot, regardless of the budget).
- `ClientWriteItem` (283) gains `Stream(StreamLaneItem)` and `StreamResyncNeeded`.
- Methods on `ClientWriterQueue`:
  - `try_push_stream(item)`: `Disconnected` if the writer is dead; `Full` if `stream_overflowed` or the
    queued bytes plus the item would exceed `STREAM_LANE_MAX_BYTES = 4 * 1024 * 1024`. If the last queued
    item is `Bytes` with a contiguous offset and under 16 KiB, extend it instead of pushing (keeps the
    item count low). Never blocks; holds the queue mutex only to push. *Why a mutex, not the lock-free
    queue the proposal first named:* herdr's `ClientWriterQueue` already guards every lane with this one
    state mutex, contended only by the reader thread (push) and that client's writer thread (pop), each for
    O(1). A separate lock-free lane would split the writer's single wake-up path. S0 measures the push
    cost under load; switch to a lock-free ring only if p99 push exceeds 20 µs. [M, S1] Measured in-process
    (`stream_lane_push_cost_under_load`, ignored test: six clients, a writer draining concurrently, debug
    build): p50 0.3 µs, p99 12.7-13.7 µs, p99.9 about 0.11 ms over three runs. The mutex stays.
  - `mark_overflowed()`: clears the queue, sets `stream_overflowed`.
  - `push_snapshot(s)`: accepted regardless of the budget (used on subscribe).
  - `reset_with_snapshot(s)`: clears the queue, clears `stream_overflowed` and `stream_resync_requested`,
    pushes the Snapshot.
- `recv()` priority: control, then ordered render, then **stream**, then the render slot. If
  `stream_overflowed && stream.is_empty() && !stream_resync_requested`, set `stream_resync_requested` and
  return `StreamResyncNeeded`.
- `client_writer_loop` (951): `Stream(item)` -> frame it with `protocol::write_message` as
  `StreamSnapshot`/`StreamBytes`/`StreamEvent` and `write_framed_bytes`. Before framing a `Bytes` item,
  pop following contiguous `Bytes` items while the total is at most 64 KiB (one frame per burst; a single
  item larger than 64 KiB is split). `StreamResyncNeeded` ->
  `server_event_tx.blocking_send(ServerEvent::StreamResync { client_id, history_rows: 0 })`. The writer thread may block
  there; it is its own thread.
- Control messages (`StreamEnded`, `ServerShutdown`) go on the control lane via `send_to_client`, so they
  can overtake queued bytes; that is intended, the stream is over.

### D8. Overflow and resync

A pushed item that does not fit makes the lane drop everything queued and the tee skip this subscriber
(`needs_snapshot`); the PTY reader never waits. The writer thread notices an empty, overflowed lane and
nudges the main loop with `StreamResync`; the main loop calls `stream_resnapshot(client_id, Overflow)`,
which builds a Snapshot at the current offset, resets the lane with it, and resumes the tee for that
subscriber. The client sees a Snapshot whose `offset` is not the next expected one and resets its model.
A client may also send `StreamSnapshotRequest` (reason `Requested`); the path is the same, so the
`stream_overflowed` flag is not required. `invalidate_all` (D5 row 7) uses the same path with reason
`Invalidated`.

### D9. Input, resize, ownership

**Input bypass.** `StreamInputSlot = Arc<Mutex<Option<StreamInput>>>`, created in the handshake and shared
by the read loop (`.send(data)`) and `ClientConnection.stream`. `StreamInput` is built by
`PaneRuntime::stream_input_handle()` and holds a cloned `PtyIoActorHandle` (under `cfg(test)`, a clone of
the test channel's `mpsc::Sender<Bytes>`) and an `Arc<PaneTerminal>`. `StreamInput::send(data: Vec<u8>)`
does what `apply_terminal_attach_input` does **minus `scroll_reset`**: if
`raw_input::complete_text_bracketed_paste(&data)` matches, take the text and send
`paste_payload(text)` (platform preparation, and brackets only when the pane enabled them; this needs the
core lock only for that case); otherwise `try_write_user_input(Bytes::from(data))`. A `Full` or `Closed`
result is logged (`warn!`, same as the `ClientInput` arm, `headless.rs:2111`) and the bytes are dropped. Before registration the
slot is `None` and input is dropped; the client sends nothing until it has the first Snapshot. The slot is
cleared in `remove_client` and on takeover, **before** `StreamEnded` is queued, so an evicted client cannot
type into the pane.

`scroll_reset` is skipped on purpose: the client owns the viewport, so typing must not move herdr's
server-side viewport, and nothing server-side reads it for this client. The main-loop forced render (the
`!perf.input_render || scroll_changed` return of the `ClientInput` arm) does not apply either.

**Resize.** `ClientMessage::Resize` -> `ServerEvent::ClientResize` -> new branch in the `ClientResize`
handler (`headless.rs:2189`): for `TerminalStream`, update `terminal_size` and `cell_size`, call
`runtime.resize(rows, cols, w, h)`, and return `false` (the existing attach branch returns `true` to
render). The truth the client applies is the `StreamEvent::Resize` the tee emits (D5 row 3), not its own
request.

**Controller and Takeover.** The stream client is the pane's Controller: same ownership map
(`terminal_attach_owners`), same lock (`direct_attach_resize_locks`, which stops shell layout from
resizing the pane, `ui/panes.rs:331, 355, 398, 436`, `client_shell.rs:551`), same restore on exit
(`remove_client_and_resize_if_needed`). Takeover rules are in D3 step 4 and are shared with attach.
Observers without resize rights remain out of scope.

### D10. Agent resume on attach stays

D3 step 6 calls `start_pending_agent_resume_for_terminal` exactly as `attach_terminal_client` does
(`headless.rs:1835`), with `allow_empty_theme = true`, before the resize and subscribe.

### D11. Housekeeping

- **Disable self-update.** At the top of `update::self_update` (`update.rs:2109`) return
  `Err("self-update is disabled in keitora-herdr; Keitora updates its bundled herdr".into())`. The prefix
  `self-update is disabled` is already special-cased in `main.rs:597` (printed plainly, no
  "update failed"). At the top of `update::auto_update` (2348) `return;` before
  `logging::update_check_started()`. Callers `app/mod.rs:594`, `app/runtime.rs:118` and `cli.rs:219` need no
  change. `cli.rs:219` will print "update failed: ..." for `channel set`; acceptable.
- **Manifest URLs** (`update.rs:25-26`): replace both with
  `https://example.invalid/keitora-herdr/latest.json` and `.../preview.json` (never fetched after the
  guard; the `.invalid` TLD cannot resolve). Leave `HOMEBREW_FORMULA_API_URL` alone (unreachable code).
  The agent-detection catalog (`detect/manifest_update.rs:16`, `https://herdr.dev/...`) is a separate
  network fetch for detection rules; it stays enabled in S1 and is revisited in [05](05-distribution.md).
- **Rename the binary:** add to `Cargo.toml`
  `[[bin]] name = "keitora-herdr" path = "src/main.rs"` and keep `[package] name = "herdr"` (there is no
  lib target, so the package name only labels crates and keeps rebases small). Update the integration
  tests' `env!("CARGO_BIN_EXE_herdr")` to `env!("CARGO_BIN_EXE_keitora-herdr")` mechanically (22 files
  under `tests/`, 71 occurrences; `grep -rl CARGO_BIN_EXE_herdr tests`).
- **Product strings to `keitora-herdr`:** `config/io.rs:22-27` `app_dir_name()` (`"keitora-herdr"`, debug
  `"keitora-herdr-dev"`, which also isolates the fork's config and state from a stock install);
  `cli/spec.rs:9` `Command::new("herdr")` and the other literal `"herdr"` command-path roots in
  `cli/spec.rs` (95, 1110, 1339), `cli/completion.rs:34, 42`, `cli/server_not_running.rs:51`;
  `cli.rs:51-53` help URLs; `update.rs:19` `HERDR_UPDATE_COMMAND` and the user-visible "herdr update" hints.
  Fix any test that asserts help or completion text after this.
  **Not renamed:** `HERDR_*` environment variables, socket file names (`herdr.sock`,
  `herdr-client.sock`), protocol/source ids such as `"herdr:devin"`, and `skills/`/`integration/` script
  names. Keitora passes explicit paths, and hooks and external tools still look for these.
- **License:** keep `LICENSE` (Apache-2.0) untouched. Add this line at the top of **every modified
  source file**, as Apache-2.0 §4(b) requires: `// Modified by Keitora (keitora-herdr, a fork of herdr
  v0.9.5): <one-line summary>.` Add the same sentence as the first lines of `README.md`. Do not claim
  upstream endorsement. General information, not legal advice; confirm with outside counsel before
  distributing (proposal, Decisions item 1).

## Tests

Extend these existing modules. Each new test names the invariant it protects.

**`src/protocol/wire.rs` `mod tests`**
- Extend `client_message_wire_tags_reflect_current_order` (1957): `TerminalStreamHello` is tag 21 and
  `StreamSnapshotRequest` is tag 22, `StreamHistoryRequest` tag 23; tags 0-20 unchanged.
- Extend `client_shell_server_message_tags_are_frozen` (2720): the five stream variants are tags 21-25.
- `stream_hello_roundtrip`, `stream_snapshot_roundtrip`, `stream_bytes_roundtrip`,
  `stream_history_request_and_chunk_roundtrip` (use `encode_to_vec` /
  `decode_from_slice` as `client_hello_roundtrip`, 1869).
- `legacy_variants_decode_unchanged_after_stream_append`: the sha256 digests already in this module still
  match (do not edit them), and `EndpointControl` still encodes to `[20, 0, 0]`.
- `stock_style_decoder_rejects_unknown_stream_tag_cleanly`: decoding a tag-21 payload as a copy of the old
  enum (a test-local mirror of tags 0-20) returns an error, not a panic.

**`src/server/client_transport.rs` `mod tests` (1435)** (use `local_stream_pair`, `test_queue_writer`)
- `handshake_negotiates_byte_stream_encoding` beside `handshake_negotiates_terminal_ansi_encoding` (1906):
  a stream hello yields `Welcome { encoding: ByteStream }` and `ServerEvent::ClientStreamConnected`; a
  plain `TerminalHello` still yields `TerminalAnsi` (stock path unchanged).
- `stream_lane_is_separate_from_render_slot_and_control`: filling the render slot does not block a stream
  push; control is delivered ahead of stream.
- `stream_lane_overflow_marks_resync_and_drops_queue` (overflow -> needs-snapshot): a tiny budget
  (`ClientStreamWriter::test_with_budget(n)`), `try_push_stream` past it returns `Full`,
  `mark_overflowed` empties the lane, `recv()` returns `StreamResyncNeeded` exactly once,
  `reset_with_snapshot` clears it.
- `stream_lane_coalesces_contiguous_bytes_and_keeps_offsets`.
- `read_loop_routes_stream_input_to_slot_without_main_loop` (input bypass ordering): write several `Input`
  messages and a `Detach`; the test slot receives the bytes in order and the event channel gets no
  `ClientInput`.
- `read_loop_ignores_duplicate_stream_hello`, `read_loop_stream_snapshot_request_emits_resync`,
  `read_loop_stream_history_request_emits_history_event`.

**`src/pane/terminal.rs` `mod tests` (3666)** (build with `GhosttyPaneTerminal::new(terminal, tx)`, as
`dirty_full_collects_bounded_viewport_patch`)
- `stream_snapshot_then_bytes_is_continuous_under_concurrent_writes`: a writer thread calls
  `process_pty_bytes` with numbered lines; the main thread subscribes mid-stream; a second
  `crate::ghostty::Terminal` is fed the Snapshot `ansi`, then the lane's `Bytes`. Assert the first
  `Bytes.offset == Snapshot.offset`, offsets are contiguous, and the client grid (via `read_ansi_screen`)
  equals the server grid at the final offset.
- `stream_events_are_ordered_with_bytes` (each OOB event ordered): one test per D5 row, asserting item
  order in the lane: resize then replay bytes (row 3), `DefaultPalette` then OSC bytes (row 4),
  `ColorScheme` (row 5), restore bytes (row 6), `invalidate_all` empties the lane and flags the subscriber
  (row 7), seed bytes and `Mode` events (rows 8-9), and the OSC 110 mid-stream injected write sits
  between the two PTY segments (row 2).
- `stream_alt_screen_snapshot_sets_primary_omitted_and_resnapshots_on_exit`.
- `stream_snapshot_respects_size_cap_and_ends_with_snapshot_too_large`.
- `stream_snapshot_history_fits_cell_budget`: at several sizes (80x24, 200x60, 120x150, and a screen
  larger than the budget) the Snapshot's history rows equal `min(window, budget_rows)`, and the screen is
  always whole.
- `stream_history_chunk_reads_rows_above_before_row`: a chunk replayed into a fresh terminal equals the
  server's rows `first_row..before_row`; `rows` is clamped to `chunk_rows` at a wide size; the Stream
  offset and the lane's byte items are untouched.
- `stream_history_chunk_after_eviction_is_clamped_or_empty`: overfill the scrollback cap; a request
  partly below `oldest_row` comes back clamped, one fully below comes back empty, both with the current
  `oldest_row`.
- `stream_history_epoch_bumps_on_resize_and_invalidate`.
- `stream_grid_checksum_matches_server_at_offset` (test-only): hash of the server's `read_ansi_screen`
  versus the client's after replay, run over a corpus including resize, theme and OSC 110 (proposal,
  Risks). A mismatch means a mutation missed the tee.

**`src/server/clients.rs` `mod tests` (533)**
- `render_targets_excludes_terminal_stream_clients`.

**`src/server/headless/tests/mod.rs`** (helpers `with_terminal_session_test_server`,
`test_client_writer`; model the new tests on `terminal_control_takeover_replaces_existing_controller`,
4623, `terminal_control_rejects_second_controller_without_takeover`, 4593, and
`terminal_attach_resize_uses_known_cell_geometry_without_pixel_mouse`, 6224)
- `stream_connect_subscribes_after_resize_and_sends_snapshot_first`.
- `stream_takeover_replaces_attach_controller_and_vice_versa` (shared ownership map).
- `stream_disconnect_clears_ownership_locks_and_subscription`.
- `stream_resize_resizes_runtime_without_render`.
- `stream_input_does_not_scroll_reset_the_runtime` (set a scrolled viewport, send input, assert
  `scroll_metrics` unchanged; contrast `terminal_attach_input_resets_scrolled_viewport`, 5719).
- `stream_pane_removal_sends_stream_ended`.
- `stream_pane_is_not_a_render_target_for_pty_output` (`pty_render_targets` excludes it).
- `stream_connect_resumes_pending_agent_before_subscribe`.

An `#[ignore]` end-to-end test in `tests/` against an isolated server (Safety protocol in the proposal)
can wait for [03](03-stream-client.md)'s contract test.

## Settled by S0, with the default used until then

- **Client VT engine** (alacritty vs ghostty-vt, [01](01-prototype.md)). Default: `VtReplay`. If S0 picks
  ghostty-vt, add `StreamSnapshotPayload::GhosttyState` as a later variant; nothing else here changes.
- **Formatter extras with a selection** (D6 [I]) and `mode_get` for modes 6, 7, 25.
- **Snapshot cost and history depth** measured against 10 MB of history. S0 measured 2000 rows over the
  gate at 80x24 loaded; the revision (01, "Revision: 500-row window") sets the default window to 500
  rows, the 150 000-cell budget per lock-held build, and chunks of at most 500 rows. 1.5 MB cap kept.
- **Lane budget** (4 MiB) and coalescing sizes (16 KiB and 64 KiB), tuned from the S0 load profile.

## Risks specific to this workstream

- **Snapshot cost.** Formatting under the lock stalls that pane's reader. Mitigation: the bounded
  window, the size cap, and one Snapshot per subscribe or resync (never per frame).
- **Out-of-band state changes missed by the tee.** Mitigation: the D5 table is exhaustive over today's
  `core.terminal.*` mutators (re-grep `core.terminal.write(`, `.resize(`, `.mode_set(`,
  `.set_default_palette(`, `.set_color_scheme(`, `.clear_screen(` when rebasing on a new herdr release),
  plus the checksum test.
- **Lock contention.** The tee push sits inside the reader's critical section. Mitigation: no allocation
  per subscriber beyond an `Arc` clone, one short queue mutex, no blocking. The lane mutex is never held
  while the core lock waits on anything else; the writer thread never takes the core lock.
- **Offset epoch.** Offsets restart when the server restarts; the client treats an unexpected offset as a
  gap and resyncs.
- **Kitty graphics** images are not in the Snapshot; their APC bytes still stream. Not handled in v1; see
  [04](04-pane-switch.md).

## Not in this workstream

The Tauri app is unchanged: it keeps Frames over the stock path, and the fork serves both modes.
