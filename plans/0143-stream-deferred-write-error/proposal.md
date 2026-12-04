# 0143: keitora-stream (Windows): a write error is blamed on the message it belongs to

From the partial-write review: on Windows the pipe transport's writes go through tokio's
`NamedPipeClient::try_write`, which is mio's `NamedPipe::write`. mio copies the bytes into its
own buffer, starts an overlapped `WriteFile` and reports the whole buffer taken at once; the
write's real result arrives later in `write_done`. A failure is stored (`State::Err`) and
returned by the **next** `write` call, without taking that call's bytes.

So today, when a link breaks:

- input `M` handed to mio is reported `Sent` though its write later failed (none of it was
  transferred: mio asserts `bytes_transferred == 0` on a failed completion), and nothing
  requeues it: lost;
- the next message `N` gets `M`'s error, is reported `Failed` and is requeued: blamed and resent
  in `M`'s place.

## Why the transport alone can't fix this on top of mio

An error from mio's `write` is either `M`'s deferred error (`M` lost) or `N`'s own immediate
`WriteFile` failure after `M` completed (`M` delivered): the same call, the same error kinds, and
mio exposes no completion status. Requeuing `M` on any later error would duplicate it in the
common case (the link breaks while idle, long after `M` completed). Probing mio's state between
writes (a zero-length write) costs an extra overlapped operation per keystroke and turns the next
keystroke's inline write into a lane hop. The wire protocol has no input sequence or
acknowledgement, and no client token across reconnects, to settle it on the server side.

## Decision: client frames are written with the crate's own overlapped writes

Reads stay on tokio/mio. Writes stop using mio and call `WriteFile` on the same handle with the
link's own `OVERLAPPED` and event, the event handle's low bit set so the completion is **not**
queued to the completion port tokio associated with the handle (documented Win32 behaviour), so
mio never sees it. Every write's result then belongs to exactly one message:

- `WriteFile` returns `TRUE`: the frame is in the pipe: `Sent`.
- `FALSE` with `ERROR_IO_PENDING`: the write is in flight. Inline (`try_send`) this is
  `Partial(msg)`: the link keeps the in-flight write and the stream queues `Flush(link, msg)`
  (from the partial-write fix), whose `flush` waits for that write's completion
  (`GetOverlappedResult` with wait) and fails exactly when that frame failed, so the stream
  requeues exactly that input. On the lane (`send`), the writer waits for its own write's
  completion before returning.
- `FALSE` with any other error: nothing was written: `Failed(msg)` / `Err`, that message
  requeued.
- `close` cancels an in-flight write (`CancelIoEx`), which completes it with
  `ERROR_OPERATION_ABORTED`: a blocked `flush`/`send` returns `Err`, and that message is requeued
  (the write was cut: the server never applies a cut frame).

One write is in flight per link at most (the writer mutex already serializes them; `try_send`
answers `Blocked` while one is in flight), so one `OVERLAPPED` and one event per link suffice.

**Cost: the crate's first hand-written `unsafe`.** `gpui/stream/Cargo.toml` records the
transport's "safe API, no hand-written unsafe" choice. This replaces it for the write half with
a small, contained module (`pipe/windows/write.rs`): `CreateEventW`, `WriteFile`,
`GetOverlappedResult`, `CancelIoEx`, `CloseHandle`, with every call's invariants documented. The
alternative (accept the misattribution, or a protocol-level acknowledgement with a client token
across the fork's server and the client) is weighed at refine.

## Tests

Over a real loopback pipe (the existing in-process `NamedPipeServer` test peer, never a live
herdr):

- a frame the server never reads, with the pipe's buffer full so the write pends, then the
  server end closes: `flush` fails and **that** message comes back (`Partial` then a failed
  `flush`), the earlier ones are not resent;
- the server end closes while idle: the next message fails immediately and is the only one given
  back (no duplicate of the earlier, delivered one);
- `close` during an in-flight write: the blocked `flush` returns `Err` promptly.

The stream-level tests already prove that a failed flush or send requeues in typed order.

## Not in scope

Unix (its `try_write` never writes inline, and `write_all` reports per message); a protocol
acknowledgement.

## Binding revisions (refine: adversarial review)

The diagnosis holds and no safe API attributes exactly (`poll_flush` is a no-op, write
readiness fires on success and error alike, `try_io` can't see mio's state). The design proceeds;
these override the text above where they differ.

- **R1 Scope of the harm, stated plainly.** Only a write that *pended* can fail later (one that
  completes at once leaves mio in `State::Ok`). The next message's bytes are never taken, so
  requeuing it is right; the harm is the pended input `M`, lost. The lane path has the same
  flaw (`write_all` returns once mio took the bytes). A zero-length probe would not help at all:
  on a broken pipe it fails at once, just as ambiguously.
- **R2 What this does not fix.** `WriteFile` returning `TRUE` means the bytes are in the pipe's
  buffer, not that the server read them; if the server dies first, that input is lost under any
  transport design. Closing that needs a protocol acknowledgement (input sequence numbers, a
  client token across reconnects, server-side dedupe), recorded as the complete fix and out of
  scope.
- **R3 The tag invariant (memory safety).** A completion that reached the port would be taken by
  mio as one of its own `OVERLAPPED` wrappers: undefined behaviour. So the write state is built
  once per connection with a **manual-reset** event created at connect (a failed `CreateEventW`
  fails the connect; never a null event), its handle stored with the low bit set, and the
  module's only `WriteFile` call goes through that type. A test proves `GetOverlappedResult`
  waits correctly on the tagged handle. mio sets no completion-notification modes on pipe
  handles (only in `afd.rs`), so nothing conflicts.
- **R4 Lifetime.** The `OVERLAPPED` and an owned copy of the in-flight frame live in one heap
  allocation per connection that never moves. mio's drop cancels only its read, so `Conn`'s
  drop cancels our write (`CancelIoEx` with our `OVERLAPPED`, which leaves mio's read alone;
  `ERROR_NOT_FOUND` is harmless) and waits for it (`GetOverlappedResult`, wait) before the
  allocation, the event or the pipe goes. `close` runs on another thread while `flush` holds the
  writer mutex, so it cancels through the allocation's raw pointer without that mutex (interior
  state in `UnsafeCell`/atomics, no `&mut` aliasing).
- **R5 The result decides, not the cancel.** After a cancel, the outcome is whatever
  `GetOverlappedResult` reports: a write that completed before the cancel landed was delivered
  (`Ok`, nothing requeued); one that was aborted or failed is `Err`.
- **R6 Cut frames and byte mode.** The client opens the pipe in byte mode (the `ClientOptions`
  default); a pending byte-mode write completes whole or fails. If the server read part of a
  frame before the link broke, it sees EOF mid-frame: the fork's server reads each frame with
  `read_exact` and treats a cut frame as a disconnect (checked for the partial-write fix), so a
  requeued input can't duplicate.
- **R7 In flight is explicit state.** The writer mutex isn't held between `try_send` answering
  `Partial` and the lane's `Flush`, so "a write is in flight" is a flag in the link's write state
  (today's non-empty `tail` plays that role): `try_send` answers `Blocked` while it's set, and
  `Partial`'s doc says the whole frame may be in flight, not that bytes were left over.
- **R8 Checked, no change: a failed lane input send already requeues.** `WriterCmd::Send` with an
  `Input` goes through `write_input`, which requeues it and the inputs behind it; only non-input
  messages are dropped (the reconnect resyncs them).
- **R9 Latency, recorded.** `WriteFile` with buffer room returns `TRUE` at once on the calling
  thread. Today, after a write that completes at once, mio answers `WouldBlock` until the runtime
  thread processes the completion packet (and right after connect, until it registers the
  handle), so a quick second keystroke takes the lane. The new path removes that hop and mio's
  heap copy. Regression test: two `try_send`s back to back, both `Sent`.
- **R10 Tests (loopback peer, never a live herdr).** The peer's `ServerOptions` gets a small
  `in_buffer_size`; a test makes a write pend by sending one large `Input` (well under the frame
  cap) while the peer reads nothing, and asserts `Partial` rather than assuming buffer sizes.
  Cases: the peer disconnects during the pending write → `flush` is `Err`; the peer drains it
  instead → `flush` is `Ok`; idle disconnect → the next `try_send` is `Failed` with only its own
  message; `close` during a blocked `flush` → `Err` within about a second; dropping the link with
  a write pending is clean; the tagged event waits; back-to-back `Sent`.
