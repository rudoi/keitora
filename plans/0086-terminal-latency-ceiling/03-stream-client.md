# 0086 / 03 — S2: `keitora-stream` (the stream client)

Part of `plans/0086-terminal-latency-ceiling.md`. Can start after S0 ([01](01-prototype.md)); consumes the
protocol built in [02](02-fork-stream-mode.md); is used by the pane in [04](04-pane-switch.md). New files
only, plus one line in the root `Cargo.toml`. Terms (Byte stream, Snapshot, Stream offset, Controller,
Takeover) are in `GLOSSARY.md`.

**Labels:** **[V]** = verified in code, with file:line; **[I]** = inference; **[M]** = measured. GPUI paths
are relative to `gpui/` on `gpui-poc` (the 0085b branch adds more files there).

## Where the code goes

- **Crate:** `gpui/stream`, package name `keitora-stream`, edition 2021, `[lints] workspace = true`.
- **Workspace:** add `"gpui/stream"` to `members` in the root `Cargo.toml` on `gpui-poc`, next to
  `gpui/terminal` (the list is at `Cargo.toml` lines 5-13 [V]).
- **Dependencies:** `std` only for the core, plus `bincode` for `PipePort` (the fork pins
  `bincode = { version = "2", features = ["serde"] }`, `Cargo.toml:30` in the fork [V]); use the same major
  version and the wire configuration that [02](02-fork-stream-mode.md) names. No async runtime in the
  stream logic: the crate uses OS threads (one reader, one writer per `ByteStream`) and
  `std::sync::mpsc`/`Mutex`/`Condvar`. S2 correction: `PipePort` on Windows owns one small
  current-thread `tokio` runtime on a dedicated thread (features `rt`, `net`, `time`, `sync`, `macros`,
  Windows-only dependency) purely to drive an overlapped named pipe handle; see the Transport note under
  `PipePort`.
  Dev-dependencies: none beyond `std` (see Tests for the RNG).
- **Direction of dependency:** `keitora-terminal` depends on `keitora-stream` (so that `TermModel`
  implements `Screen`, [04](04-pane-switch.md)). `keitora-stream` must **not** depend on
  `keitora-terminal`, so it defines its own `Size`, `PaneId` and constants.

## The interface (design-it-twice)

Three designs were compared: minimal, flexible, and optimised for the common caller.

**Decision: a hybrid.** The minimal design is the module's interface. The flexible design contributes its
replay adapter. The common-caller design's scroll routing and cursor hold go into the terminal model, not
the stream module ([04](04-pane-switch.md)).

### `keitora-stream`: the deep module with a small interface

The public interface is exactly this. Nothing else in the crate is `pub` except the port adapters and test
doubles listed below.

```rust
pub struct PaneId(pub String);                 // the id [02] says the hello carries
pub struct Size { pub cols: u16, pub rows: u16 } // never zero: constructors clamp to 1, like PaneSize

pub type Wake = Arc<dyn Fn() + Send + Sync>;

impl ByteStream {
    pub fn connect(port: Arc<dyn StreamPort>, pane: PaneId, size: Size, history_rows: u16, wake: Wake) -> ByteStream;
    pub fn pump(&mut self, screen: &mut dyn Screen) -> Pump;
    pub fn send(&self, out: Out) -> Result<(), SendError>;
    pub fn diagnostics(&self) -> StreamDiagnostics;
}

pub trait Screen {
    fn reset(&mut self, snapshot: &Snapshot);
    fn feed(&mut self, bytes: &[u8]);
    fn event(&mut self, event: &StreamEvent);
    fn history(&mut self, chunk: &HistoryChunk);   // older rows for the archive (04); never resets
}

pub enum Pump { Idle, Changed { more: bool }, Ended(EndReason) }

pub enum EndReason {
    TakenOver, PaneExited, PaneGone, Incompatible(String), Unreachable, Detached,
}

pub enum Out { Input(Vec<u8>), Resize(Size), FetchOlder } // older history in chunks (04, "History beyond the window"); quality pass: was FetchHistory { before_row, rows }
pub enum SendError { Ended, QueueFull, TooLarge }
```

`Snapshot`, `HistoryChunk` and `StreamEvent` are the decoded forms of the messages in
[02](02-fork-stream-mode.md), sections D6 (Snapshot, `StreamHistoryChunk`) and D4–D5 (tee and out-of-band events) (the ordered out-of-band events: resize, theme/palette, color scheme, clear,
seeding). This document does not redefine their fields; the type definitions are written once, from the
02 wire section, when S2 starts. `connect` never blocks and never fails: every failure is reported through
`pump`.

- **Threads and `Send`.** `ByteStream` is `Send` but `pump` takes `&mut self`, so it is called from one
  thread, the UI thread. `Screen` need not be `Send`. The reader thread decodes into a local queue and
  calls `wake` after enqueueing; `wake` is coalesced (at most one call outstanding until the next `pump`)
  and must be cheap and non-blocking (the GPUI pane passes a closure that notifies its entity).
- **`Screen` is a sink.** It gets no handle back to the stream, so the parser *cannot* answer queries. The
  type system enforces that.
- **Recovery is hidden.** Offset gaps, server overflow ("needs snapshot"), local overflow, dropped links
  and server restarts all surface to the pane as one new `reset`, then `feed` continues. Only terminal
  states surface as `Pump::Ended`, and `Ended` is **sticky**: every later `pump` returns the same
  `Ended(..)`, and every later `send` returns `Err(SendError::Ended)`.
- **`EndReason` meanings** (the mapping from the wire is fixed in 02, D7–D8; the stream maps a wire
  end reason or link error as follows):

  | `EndReason` | Cause |
  |---|---|
  | `TakenOver` | the server says another client became the Controller of this Pane (Takeover) |
  | `PaneExited` | the server says the Pane's process exited |
  | `PaneGone` | `open` or the hello answers "no such pane", or the server says the Pane was closed. No reconnect |
  | `Incompatible(msg)` | the hello is rejected for a protocol or mode mismatch, or the server closes the connection after the hello without any reply (a stock server drops an unknown hello silently, 02 D1), or sends no reply within 2 s. `msg` is the server's text, or "no reply to stream hello". No reconnect |
  | `Unreachable` | 10 consecutive failed connection attempts (see Recovery) |
  | `Detached` | the server closed the stream on purpose with the wire reason "detach" and no other cause (for example the server released it). No reconnect. Dropping the `ByteStream` closes the link silently and is never reported as `Detached`. S2: a plain `ServerShutdown` message and the wire reason `ServerShutdown` also map to `Detached` (02 D1: the stream ends; the text goes to `last_error`), and `SnapshotTooLarge` maps to `Incompatible("snapshot too large for one frame")` |

- **Ordering and budget.** The queue is strictly ordered. A Snapshot discards every item queued before it
  (they are stale by definition) and the resync counter goes up by one if anything was discarded.
  `pump` applies queued items in order until it has fed **256 KiB** of bytes in this call (a `Bytes` item
  may be split at the boundary; the VT parser carries state across `feed` calls), then returns
  `Changed { more: true }` if items remain, else `Changed { more: false }`. Events and `reset` cost zero
  budget. `Idle` means nothing was applied. When `more` is true the pane must call `pump` again on the next
  frame (not in a loop). **Quality pass:** the pump re-arms the stream's own `wake` when `more` is true
  (the pane keeps no separate rewake), takes the whole queue under one lock per call, and applies at most
  one history chunk per call (each is parsed on the pumping thread), `more` when others wait.
- **Input.** `send(Out::Input(bytes))` goes on its own writer lane, never behind output work. **Quality
  pass:** when the lane is empty and the transport takes the whole frame without waiting
  (`Link::try_send`), it is written on the calling thread instead; otherwise it queues on the lane, and
  a partial write leaves its tail for a queued `Link::flush`, so order is kept. Unix keeps the lane. A single
  `Input` over **1 MiB** (1 048 576 bytes, the same value as today's `PASTE_LIMIT`, `terminal/src/paste.rs:23`
  [V]) returns `Err(SendError::TooLarge)` and sends nothing; it is never truncated or split. Input is
  never reordered. The stream does no paste bracketing or sanitising: the caller passes the finished bytes
  (the pane composes pastes with `paste::paste_block`, [04](04-pane-switch.md)).
- **History window.** `connect`'s `history_rows` is the Keitora setting `terminal.snapshot_history_rows`
  (default 500), clamped here to `0..=10_000`; the hello carries it, and so does every reconnect's hello.
  The server puts as many of those rows in the Snapshot as its cell budget allows (02, D6). If the
  Snapshot's `window_rows` is more than its `history_rows_sent`, the stream fetches the rest
  **unasked**: after each `reset` it sends `StreamHistoryRequest { before_row, rows }` from the Snapshot's
  `history_first_row` downward, one request outstanding at a time, the next only after the previous
  chunk arrived, until the window is filled or `oldest_row` is reached. The pane just sees
  `Screen::history` calls after the `reset`. `send(Out::FetchOlder)` asks for the 500 rows above the oldest
  row asked for so far (the pane's scroll-to-top, 04). **Quality pass:** the stream is the only owner of
  history fill, epoch and the request in flight; `FetchOlder` is idempotent (a no-op while the fill runs,
  while a request is in flight, when the server has nothing older, or after a `Resize` until the next
  Snapshot), and `StreamDiagnostics::can_fetch_older` says whether it would send. **Review fix:** after a
  confirmed `Resize` the stream asks for that Snapshot itself (`StreamSnapshotRequest { history_rows: 0 }`,
  keeping the window) once no newer size request is pending and none is already on its way, so a drag
  asks once it stops outrunning the server and `FetchOlder` works again after every resize. A chunk is delivered
  through `history` in queue order (at most one per pump), and is dropped by the stream (not delivered) if
  its `history_epoch` is not that of the latest Snapshot or `Resize` event; a `reset` cancels the
  outstanding fill and starts a new one from the new Snapshot.
- **Size.** The truth of the grid size comes from `StreamEvent::Resize` (and from the Snapshot).
  `send(Out::Resize(size))` is only a request, and is **deduplicated**: it is dropped (`Ok`) if `size`
  equals the last requested size, or equals the last size the server confirmed and nothing newer was
  requested. The last requested size is also what a reconnect's hello carries, so the pane keeps its size
  across a resync. `connect`'s `size` is the first request. **Review fix:** a request stays pending until
  a confirmation of *that* size arrives (one answering an older request leaves it pending, so going back
  to the older size is sent), and a deduplicated request still becomes the last requested size (the
  server skips an identical size without an event, so it is never sent).
- **Diagnostics.** `StreamDiagnostics { epoch: u64, resyncs: u64, reconnects: u64, queued_bytes: usize,
  last_error: Option<String>, can_fetch_older: bool, skipped_events: u64 }` (`can_fetch_older` added in the quality pass, `skipped_events` in the review fixes). `epoch` goes up by one on every `Screen::reset`; `resyncs` counts every
  recovery (gap, server overflow, local overflow, link drop); `reconnects` counts successful re-opens;
  `skipped_events` counts stream events that did not decode (a newer server's variant): the event frame
  is length-prefixed, so it is skipped whole at its offset instead of dropping the link.
  Used by the perf overlay so hidden resync storms are visible.

### Recovery rules (fixed defaults)

| Rule | Value |
|---|---|
| Per-frame pump budget | 256 KiB of fed bytes |
| Local queue cap | 8 MiB of queued bytes (items counted by payload length). Over the cap the reader thread drops the whole queue and resubscribes, which yields a new Snapshot. The pane sees one `reset`. S2: "resubscribe" is a `StreamSnapshotRequest { history_rows: 0 }` on the same link, discarding everything until the Snapshot arrives (02 D8; reopening would race the server's controller check) |
| Offset check | each `Bytes` must start at exactly the next expected Stream offset. Any other offset (a gap or a repeat) is treated as a gap: drop the queue, resubscribe |
| Reconnect backoff | 50 ms, then doubling to a cap of 2 s (50, 100, 200, 400, 800, 1600, 2000, ...) |
| Attempt budget | 10 **consecutive** failures (an `open` error, or a link that dropped before delivering a Snapshot) end the stream with `Unreachable`, after about 9 s. The count resets to zero when a Snapshot arrives. A link that dropped *after* a Snapshot restarts the count at zero and retries immediately, then backs off. **Review fix:** a link that drops less than 1 s after its Snapshot is a *quick drop* (a server that fails the same way after every Snapshot would otherwise be a hot reconnect loop): the first is retried at once, the next consecutive ones back off (50 ms doubling to 2 s), and 10 in a row end the stream with `Unreachable`; a link that lasted longer resets the quick-drop count |
| Input before the first Snapshot | queued in order, capped at 64 KiB total; beyond that `send` returns `Err(QueueFull)`. Flushed right after the first Snapshot. The same queue and cap apply while reconnecting (input typed during a reconnect is kept and flushed after the next Snapshot) |
| Input whose send failed | **Review fix:** an `Input` the link failed to send (an inline `TrySend::Failed`, or a lane `send` error) goes back to the front of the pending input, after earlier failed ones and before input typed while the link was down, within the same 64 KiB cap (over it, it is lost and `last_error` says so); it is sent after the next Snapshot on the same pane. The lane sends input on the link live when it gets to it, so input queued for a replaced link goes on the new one. Any terminal end (`PaneGone`, `PaneExited`, `Incompatible`, `TakenOver`, `Detached`, `Unreachable`) drops the pending input, so keystrokes never replay into a later process. A message a `TrySend::Partial` left half-written is not resent if the link dies before its flush |
| Resubscribe hello size | the last requested `Size` (see Size above) |

### Port at the seam (remote but owned)

```rust
pub trait StreamPort: Send + Sync {
    fn open(&self, pane: &PaneId, size: Size, history_rows: u16) -> Result<Box<dyn Link>, LinkError>;
}
pub trait Link: Send + Sync {                          // S2: &self, so the reader thread can block in
    fn recv(&self) -> Result<LinkMsg, LinkError>;      // recv while the writer thread sends
    fn send(&self, msg: ClientMsg) -> Result<(), LinkError>;
    fn try_send(&self, msg: ClientMsg) -> TrySend { TrySend::Blocked(msg) } // quality pass: inline write
    fn flush(&self) -> Result<(), LinkError> { Ok(()) }  // the rest of a TrySend::Partial
    fn close(&self);                                   // unblocks recv with Err(Closed); idempotent
}
pub enum TrySend { Sent, Blocked(ClientMsg), Partial, Failed(ClientMsg, LinkError) } // review fix: Failed hands the message back
pub enum LinkError { NotFound, Incompatible(String), Refused(String), Closed, Io(String) }
```

`LinkMsg` and `ClientMsg` mirror the server-to-client and client-to-server messages of
[02](02-fork-stream-mode.md); `LinkMsg` has one variant per wire message (Snapshot, bytes with offset,
ordered event, history chunk, end with a reason, server shutdown; S2: the fork has no needs-snapshot
message, a server overflow arrives as a Snapshot with reason `Overflow`). `NotFound` maps to `PaneGone`, `Incompatible` to
`Incompatible`, `Refused`, `Closed` and `Io` count as one failed attempt for the budget. `open` performs the
hello and returns once the server accepted it; the Snapshot arrives as the first `recv`.

Three adapters:

- **`PipePort`** (production) holds all bincode and hello knowledge. It connects to the fork's **client
  protocol socket** (the one `ClientMessage` hellos go to), not the JSON API socket. The fork derives that
  path in `src/server/socket_paths.rs`: `HERDR_SOCKET_PATH` with `-client` inserted before `.sock`, else
  `HERDR_CLIENT_SOCKET_PATH`, else the session data dir (`client_socket_path`,
  `client_socket_path_from_overrides` [V]). `PipePort::new(path: PathBuf)` takes an explicit path;
  `PipePort::from_env()` applies exactly the first two rules to the process environment. A helper
  `derive_client_socket(api_socket: &Path) -> PathBuf` repeats rule 2 (so the GPUI app can derive it from
  the `socket` field of `status server --json`, `terminal/src/herdr.rs:491` [V]) and has a unit test with
  placeholder paths. No user paths are hardcoded. Transport: a named pipe on Windows, a Unix socket on
  macOS. **Settled in S2 [V]:** on Windows the client socket is a **byte-mode** named pipe named
  `\\.\pipe\` + the socket path string verbatim (the fork's `ipc.rs` `connect_local_stream` uses
  interprocess `GenericNamespaced`, which prepends `\\.\pipe\` to `path.to_string_lossy()`; so a
  forward-slash override keeps its spelling, e.g. `D:/scratch\herdr-client.sock`). **Correction:**
  `std::fs::OpenOptions` gives a synchronous handle, and on a synchronous pipe handle a blocked read stalls
  a write on the same file object (even through `try_clone`), which breaks the `Link` contract (reader
  blocked in `recv` while the writer sends). herdr's own client works around it by polling
  `PeekNamedPipe` with 1 ms sleeps, which would add up to 1 ms to a ~0.36 ms path. `PipePort` instead opens
  the pipe **overlapped** through `tokio::net::windows::named_pipe::ClientOptions` (safe API, no
  hand-written `unsafe`) on its own runtime thread; `recv` and `send` each `block_on` that runtime's
  handle from their own thread, and `close` wakes a blocked `recv`. Unix keeps `UnixStream` with blocking
  reads. Frames are capped at the fork's `MAX_FRAME_SIZE` (2 MiB, `claimed > max` refused before any
  allocation). **Takeover (S2 decision):** `PipePort` sends `takeover: true` by default (Keitora is the
  Controller of the pane it shows, and a reconnect must not be refused by its own stale registration);
  `with_takeover(false)` makes the server's "already has a controller" refusal come back as
  `LinkError::Refused`. `open` waits up to 2 s for `Welcome` and then up to 5 s for the first stream
  message: `StreamEnded { PaneNotFound }` maps to `NotFound`, a `ServerShutdown` to `Refused(text)`, and
  anything else (normally the Snapshot) is handed to the first `recv`.
- **`MemPort` plus `MemServer`** for tests. `MemServer` is the scripted far end, with `push(bytes)`,
  `event(StreamEvent)`, `gap()` (skip an offset), `overflow()` (drop undelivered messages, then a Snapshot with reason `Overflow`), `takeover()`,
  `restart(keep_pane: bool)` (drop the link; `keep_pane = false` makes the next `open` return `NotFound`),
  `exit()`, `fail_opens(n)` (the next `n` opens return `Io`), `history(rows, window, budget_rows)` (a
scripted retained history: the toy Snapshot carries `min(window, budget_rows)` of it and answers each
`StreamHistoryRequest` with the rows asked for, clamped to 500; `evict(n)` drops the oldest `n`), and `input() -> Vec<u8>` (every `Input` byte the client has sent, in order; the pane's no-reply test in 04 asserts it is empty). It keeps the **true byte sequence** it
  has pushed and can produce a Snapshot of "the bytes so far" (a toy Snapshot: the sequence itself, which
  `reset` replays), so tests can compare.
- **`ReplayPort`** for S0 parity runs and benchmarks: plays back a recorded stream file. The recording
  format is the one S0 writes in [01](01-prototype.md) (a Snapshot plus timed byte chunks); this adapter is
  written against that format, so if S0 has not fixed it yet, define a minimal one here (a length-prefixed
  list of `(delay_us, bytes)` after an optional Snapshot) and make S0's recorder emit it.
  **Settled in S2 [V]:** S0 fixed the format (`spikes/gpui-term/core/src/stream_tap.rs`): a `.kstream` is
  one pane's `Bytes` records back to back, each `u32 LE length` (of what follows), `u8 tag = 10`,
  `u32 pane_raw`, `u64 end_offset` (the offset after the data), `u64 server_qpc`, data. It carries **no
  Snapshot**, so `ReplayPort` opens every link with an empty toy Snapshot at the first record's start
  offset and the hello's size, then sends each record as bytes at its offset; timing comes from the
  `server_qpc` deltas when the caller names the QPC frequency (as fast as possible otherwise). Records must
  be one pane's contiguous chain; after the last one `recv` blocks until `close`, like a quiet pane.

An `#[ignore]` contract test (below) checks that `PipePort` and `MemServer` agree.

### Where other responsibilities live

`keitora-terminal`'s `TermModel: Screen` owns local history (quality pass: its `HistoryArchive` is a
plain row store, rows numbered by absolute server row with a cap, and `wants_older_history` says
whether it has room; what is asked for and in flight is the stream's), wheel routing (alt-screen arrows, mouse
reports, local scroll) and the Windows cursor hold (fast path for printable text on the same row; it asks
for one wake when the hold expires). That is S3 ([04](04-pane-switch.md)).

### Rejected

- multiplexing every pane over one connection (herdr attaches one client per terminal, and it shares one
  point of failure)
- observers, taps and unknown-event passthrough (no caller)
- the stream module owning the VT model (wide trait, poor locality)
- a parsing thread with a shared mutex (decide from S0 data: start with a budgeted pump on the UI thread)

## Tests

All tests run without a live server except the ignored contract test. Files: unit tests in each module
(`#[cfg(test)]`), integration tests in `gpui/stream/tests/`.

**RNG.** The gpui workspace uses neither `proptest` nor `rand` [V: no such dependency in `gpui/*/Cargo.toml`;
only `src-tauri/Cargo.toml:56` has `rand`]. It has a seeded `XorShift` at `terminal/src/perf/typing.rs:22`.
Decision: **a seeded RNG, no new dependency.** Copy that 15-line `XorShift` into
`gpui/stream/tests/common/rng.rs` (the stream crate cannot depend on the terminal crate). Run each
property over seeds `0..256`; on failure the assertion message prints the seed so it replays.

- **Fault-mix property test** (`tests/fault_mix.rs`): for each seed, a `MemServer` pushes random byte
  chunks (0-64 KiB), random events and random faults (gap, overflow, takeover is excluded here, restart with
  `keep_pane = true`, `fail_opens(0..3)`), while a recording `Screen` is pumped at random points. Invariant:
  after the server goes quiet and the test pumps until `Idle`, the bytes the `Screen` holds (the last
  `reset`'s Snapshot replayed, then every `feed` since) equal the server's true byte sequence, and the
  events seen since the last `reset` are exactly the events pushed since that Snapshot's offset, in order.
- **One unit test per `EndReason`**: `TakenOver` (`takeover()`), `PaneExited` (`exit()`), `PaneGone`
  (`restart(false)`, and an `open` that returns `NotFound`), `Incompatible` (a `MemPort` that answers the
  hello with `Incompatible("x")`, and the text is carried), `Unreachable` (`fail_opens(10)` ends it; with
  `fail_opens(9)` it recovers), `Detached`. Each also asserts stickiness: a second `pump` returns the same
  value and `send` returns `Err(Ended)`.
- **Budget and `more`**: push 600 KiB; the first `pump` feeds exactly 256 KiB and returns
  `Changed { more: true }`; the third returns `Changed { more: false }`; a fourth returns `Idle`. Events
  between chunks keep their order across the budget boundary.
- **Local overflow**: push more than 8 MiB without pumping; the next `pump` yields a `reset` (epoch +1,
  `resyncs` +1) and no `feed` of the dropped bytes.
- **Snapshot discards earlier work**: queue bytes, then a Snapshot, then bytes; the `Screen` sees only
  `reset`, then the later bytes.
- **History fill**: with `history(2000, 1500, 300)` the `Screen` sees one `reset`, then exactly
  `Screen::history` chunks covering the 1200 window rows the Snapshot lacked, newest first, each one only
  after the previous request was answered (one outstanding); `Out::FetchOlder` sent meanwhile is a no-op,
  and after the fill it asks once for the chunk above, however often it is sent; after `evict` the fill stops at `oldest_row`; a chunk with a stale
  `history_epoch` (a `Resize` event in between) is dropped; a `reset` restarts the fill.
- **Resize dedupe**: `send(Resize(a))` twice sends one wire message; a request equal to the confirmed size
  sends none; a changed size sends one; the reconnect hello carries the last request. Review fixes: going
  back to an older size while a newer request is pending is sent (`MemServer::hold_resizes`); a settled
  resize asks for one Snapshot and `FetchOlder` works after it; failed input sends come back in order after
  the reconnect; quick drops back off and end `Unreachable`; an undecodable event is skipped
  (`MemServer::unknown_event`).
- **Input**: more than 64 KiB before the first Snapshot returns `QueueFull`; what was queued is flushed in
  order after the Snapshot; an `Input` over 1 MiB returns `TooLarge` and a 1 MiB one is sent whole.
- **Backoff**: with a manual clock injected into the reconnect loop (a `trait Sleeper` the reader thread
  uses; tests record the requested sleeps), the sleeps are 50, 100, 200, 400, 800, 1600, 2000, 2000, 2000.
- **`derive_client_socket`**: placeholder paths (`D:/scratch/herdr.sock` becomes
  `D:/scratch/herdr-client.sock`).
- **Replay**: `ReplayPort` on a small checked-in fixture reproduces the recorded bytes.
- **Contract test** (`gpui/terminal/tests/stream_contract.rs`, `#[ignore]`): it lives in `keitora-terminal`
  because that crate owns the isolated-server guards (`terminal/src/isolated/`) and can depend on
  `keitora-stream`, while the stream crate cannot depend on it. It connects `PipePort` to an isolated fork
  server and runs the same scripted scenario as `MemServer` (open, write, resize, take over, exit). It
  runs only against an isolated server under the Safety rules in the proposal, and kills only the PID it
  launched; never against the live server.

## Open points that depend on 02

These must match the wire section of [02](02-fork-stream-mode.md) when S2 starts. Until 02 states them,
the defaults here stand:

- which id the hello carries (`pane_id` or `terminal_id`, both exist, `terminal/src/herdr.rs:498`)
- the Windows transport of the client socket (settled in S2: a byte-mode named pipe opened overlapped, see `PipePort`)
- the exact end reasons on the wire (the table above assumes taken-over, exited, closed, detach)
- that the server writes `Input` bytes to the PTY verbatim (no paste re-wrapping), see [04](04-pane-switch.md)
