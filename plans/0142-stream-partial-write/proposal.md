# 0142: keitora-stream's partial-write loss and sleep-then-assert-nothing checks

Two follow-ups from the stream load-race work.

## 1. Input lost when a partly written input's flush fails

`ByteStream::send_link` writes input inline with `Link::try_send`. When the transport takes only
part of the frame (`TrySend::Partial`), the link keeps the rest and the stream queues a
`WriterCmd::Flush(link)`. If that flush fails, `writer_loop` closes the link, and the input is
gone: only the link knew it, and nothing requeues it. Every other failed input write
(`TrySend::Failed`, a lane `send` that fails, `write_input`) requeues the bytes for the next
Snapshot.

**Facts.** The pipe transport's `try_send` (`pipe.rs`) writes a framed message; on a short write
it keeps `framed[n..]` and returns `Partial`. `flush` writes that tail with `write_frame(&[])`
and fails only before the tail is fully written. The server reads frames whole: a frame cut short
by a link that broke is never applied. So when the flush fails, none of that input reached the
pane, and the whole input is what must be sent again (sending it again can't duplicate it).

**Decision.** `TrySend::Partial` carries the message back (`Partial(ClientMsg)`), the lane's
`Flush` carries it (`WriterCmd::Flush(link, msg)`), and a failed flush requeues the message's
input before the link closes, exactly as a failed lane `send` does (`requeue_input`, which keeps
typed order). A non-input message that fails mid-frame needs nothing back (the reconnect resyncs
size and requests). The transport reports what it wrote in the only form the stream can use:
"all of it" (`Sent`), "none of it" (`Blocked`/`Failed`, message back) or "part of it"
(`Partial`, message back for the case the rest never makes it).

**Test.** A link fixture whose `try_send` answers `Partial` for an input and whose `flush` then
fails: the input reaches the server after the reconnect, once, in typed order with what followed
(a unit test on `State`/`writer_loop` where the `Link` is a fake, plus a `stream_rules` case on
the memory transport if it can model a partial write).

## 2. Sleep-then-assert-nothing checks

Eight `stream_rules` checks sleep 20 ms and then assert that nothing more happened (no further
history request, snapshot request, resize or input; one wake). Under load 20 ms proves nothing:
the extra request could come later, so the check can only pass falsely.

**Decision.** A `settle(&server, &stream)` helper in `tests/common`: wait until the server
reports the client `quiet()` (it has taken every message of the open link and is back waiting,
so anything the reader thread did in reaction is queued) and the writer lane is empty
(`diagnostics().lane_pending == 0`, so every queued send returned), then read `quiet()` again and
require the same reading (nothing reached the client in between). The checks call `settle` in
place of the sleep, so "nothing more happened" is asserted at a point where it would have
happened. The wake check (`pump` holding work) settles the same way before it counts wakes.

## Not in scope

The fault-mix flake itself (landed with #135); other transports than the pipe and memory ones.

## Binding revisions (refine: adversarial fact-check)

No blockers; the design holds. These override the text above where they differ.

- **V1 What `Sent` means, and what this fix covers.** On Unix the pipe's `try_write` always
  answers `WouldBlock`, so `Partial` never happens there; on Windows mio hands the whole buffer
  to an overlapped write and reports it taken, so a short count (`Partial`) is close to
  unreachable. The fix still closes a real hole in the `Link` contract. On Windows, though,
  `Sent` (and a `send`/`flush` that returned `Ok`) means "handed to the transport", not
  "delivered": an overlapped write that fails later reports its error to the next write, so that
  earlier input is lost with nothing requeued and a later message is requeued instead. That is
  recorded as a known gap and a follow-up, out of this task's scope.
- **V2 Duplication checked safe.** `write_frame` fails only before every byte was taken; the
  fork's server reads each client frame whole (`read_exact` on length and payload) and treats a
  cut frame as a disconnect; the memory server applies whole messages under its lock.
- **V3 The requeue happens in `writer_loop`'s `Flush` arm:** upgrade the shared state, lock,
  `requeue_input` (input only), unlock, then `close()` the link, as `write_input` does. Order
  holds: `Flush` is first on the lane (it was empty when `try_send` answered), so the flushed
  input goes back before the inputs queued behind it, which fail and requeue after it.
- **V4 Sites:** `port.rs` (`Partial(ClientMsg)` and its doc), `pipe.rs` (`TrySend::Partial(msg)`),
  `stream.rs` (`WriterCmd::Flush(link, msg)`, its constructor, the `writer_loop` arm and doc). No
  other `Link` returns `Partial`; nothing outside the crate matches on `TrySend`.
- **V5 The stream-level test uses a wrapper link,** not `MemLink` (whose `try_send` always
  answers `Blocked`): on a flagged input its `try_send` answers `Partial(msg)` without forwarding,
  and its `flush` fails; the stream closes the link, the reconnect follows, and the server's
  input is `abc` exactly once.
- **V6 `settle` reads in a fixed order and retries:** `quiet()` (q1), then
  `lane_pending == 0`, then `quiet()` (q2), accepting only `q1 == q2` (some), and looping until the
  usual test timeout otherwise. Reading the lane first would race a message the reader takes in
  between. `quiet()` is `None` while no link is open, so it waits through a reconnect; calling it
  after the stream ended waits to the timeout (said in its doc). All eight sites settle with it;
  at the wake-count site only `pump` clears the pending wake, so it is sound either way.
