# 0145: keitora-stream input acknowledgements, and `TrySend::Partial` renamed

Two follow-ups from the deferred-write-error fix.

## 1. Input the server never applied

**Today.** The client (`gpui/stream`) sends each `Input` once. A send that fails is put back
(`requeue_input`) and sent again after the next Snapshot. Since the overlapped-write fix, a
Windows write's failure is reported for its own frame. One window stays open: a write that
*succeeded* only reached the pipe's buffer. If the link breaks before the server reads that
frame, or after it reads it but before it hands the bytes to the pane, the input is lost and
nobody knows. The server also drops input on its side today: its input slot is empty around a
takeover or a registration (`StreamInputSlot::send` returns `false`), and a full or closed PTY
writer drops the bytes (`StreamInput::send` only logs).

**Facts about the fork (keitora-herdr, pinned at `f39ce424`, protocol 22).**

- `check_client_version` accepts only an exact match. Any other version gets a `Welcome` with
  `error: Some(..)` before anything else happens, and the connection is closed.
- `ClientMessage` and `ServerMessage` are bincode enums. New variants go on the end (the
  byte-stream messages already do), and old tags stay byte-identical. An unknown tag is a decode
  error on either side.
- Stream input goes from the client's reader thread straight to the pane's PTY actor
  (`StreamInputSlot` → `StreamInput::send` → `try_write_user_input`), not through the main loop.
- Server-to-client stream messages go out on the per-client stream lane (`StreamBytes`,
  `StreamEvent`, `StreamSnapshot`, ...), whose overflow marks a resync.

**Proposed protocol (23).**

- **Client to server, appended:**
  - `StreamInput { seq: u64, data: Vec<u8> }`: input with a sequence number that rises by one
    per message within an *input session*.
  - `StreamInputSession { session: u64, next_seq: u64 }`: sent right after the hello. `session`
    is random, made once per `ByteStream` and kept across its reconnects. `next_seq` is the seq
    of the oldest input the client still holds unacknowledged.
- **Server to client, appended:**
  - `StreamInputApplied { session: u64, seq: u64 }`: every input up to `seq` was handed to the
    pane's writer. It goes out on the stream lane, coalesced, so a run of keystrokes costs one
    small message.
  - On a `StreamInputSession` for a session the server knows for that terminal, the first ack
    states the last seq it applied. The client drops what that covers and sends the rest again,
    in order, once. For an unknown session (a server restart, or a terminal another client has
    since controlled), the server answers that it applied nothing for it. The client then sends
    everything it holds, which is today's behaviour.
- **Server state:** one record per terminal, `(session, last_applied_seq)`, owned by the
  terminal's stream controller state. It outlives a client's disconnect for as long as the
  terminal does, and a takeover by another session replaces it.
- **What "applied" means:** the bytes were handed to the pane's PTY writer
  (`try_write_user_input` returned `Ok`). An input the server drops (empty slot, full writer) is
  not acknowledged. Whether the server should instead close the link so the client resends is
  decided at refine.

**Client.**

- The stream keeps sent inputs until they are acknowledged, under the existing pending-input cap.
  An input that hits the cap without an ack is dropped as today.
- On reconnect, the inputs the server reports applied are dropped, and the rest go out after
  the Snapshot in typed order, through the same path that sends the pending input.
- The writer lane's requeue paths (`requeue_input`) and the unacknowledged list merge into one
  ordered list. What fails to send and what was sent but never acknowledged are the same thing
  to the stream.

**Rollout and backward compatibility.**

- The new client says hello with version 23. A protocol-22 server (the pinned fork until the pin
  moves, or a still-running older managed server after an app update) answers `Welcome` with an
  error naming the version. The port then says hello again with 22 and runs without acks:
  today's behaviour, reported in diagnostics.
- The new server accepts both 22 and 23 for the byte-stream hello: a 22 hello gets no acks, and
  the attach/shell hellos keep the exact-match rule.
- The fork change goes on a new `keitora-145` branch off the fork's `keitora`. The pin
  (`scripts/herdr-fork.json`: `commit`, `build_id`, `version`, `protocol`) moves in the same
  task, as #138 did.

**Cost.** This is a fork protocol change, a server-side session record, a client-side
unacknowledged list with resend, a downgrade path, and tests on both sides plus a fork build.
That is larger than a normal lane task. Refine weighs it against what it closes: input lost only
when a link breaks after a frame went out but before the pane got it, while the server lives on.
(When the server dies, its panes die with it.)

## 2. `TrySend::Partial` renamed `InFlight`

No transport writes part of a frame any more. Windows either takes the whole frame at once or
has its write in flight; Unix never writes inline. The variant becomes
`TrySend::InFlight(ClientMsg)`, with one meaning: taken, and its outcome is `flush`'s. The
lane's `WriterCmd::Flush` and the docs follow, and so do the test fixture's
`Fail::PartialThenFlushFails` and its names. This is a mechanical change that can land first,
as its own slice.

## Tests

- **Fork:** handshake (v23 with session, v22 without acks, other versions rejected);
  `StreamInput` acked in order and coalesced; a reconnect with the same session reports the last
  applied seq; an unknown session reports none; a takeover replaces the record; input dropped by
  the server is not acked. Run in the fork with every `HERDR_*` stripped and scratch XDG dirs
  (gpui/FRICTION.md).
- **Client:** a memory-transport test where the link breaks after a send that "succeeded" but
  was never applied, so the input arrives once after the reconnect; one where it *was* applied
  but the ack was lost, so no duplicate arrives; the 23 → 22 downgrade on a loopback pipe peer;
  the unacknowledged list respecting the cap.
- Never a live herdr: loopback peers, the memory server, and isolated fork servers only.

## Not in scope

Input lost because the pane's PTY writer was full (that is backpressure, separate work); a
server restart (its panes are gone).

## Refine verdict: reduce scope (binding)

The adversarial review checked each loss case against the code. These findings override the
design above.

- **R1 The ack design adds duplicates.** Under the design, the client would hold input the server
  already applied. "Unknown session → resend everything" then repeats keystrokes after a takeover,
  and after the Unix live update (`disconnect_all_clients_for_handoff`), where the panes survive
  but the per-terminal record would not. Today only input that failed to send is resent.
- **R2 The one realistic loss is a server-side race that needs no protocol change.**
  `connect_stream_client` queues the Snapshot (`runtime.stream_subscribe`) before it opens the
  input slot (`input.set(...)`). The client sends input as soon as it has the Snapshot, so input
  read in that gap is dropped ("stream input before registration, dropping"). Verified in the
  fork's `src/server/headless.rs`. Fix: set the slot before subscribing, and clear it if the
  subscribe fails. Nothing sends input before its Snapshot, and a takeover already clears the
  old owner's slot.
- **R3 The other cases are correct, or out of scope.**
  - An empty slot after a takeover or pane end must drop the input.
  - On a local pipe or socket, the client closes a link only after a failed send (already
    requeued) or when the server ends it.
  - A full PTY writer (1024-deep queue) is backpressure, which is separate work.
- **R4 Size.** The protocol ack design is about 2.5–3× a normal task: a fork protocol and
  version split, lane plumbing with acks re-sent after resets, handoff persistence, a client
  held list merged into the requeue ordering, a downgrade with caching, and a pin bump.

**Reduced scope (approved by the orchestrator):**

1. Rename `TrySend::Partial` to `InFlight` (client only).
2. Fork branch `keitora-145`: open the stream input slot before the Snapshot is queued (clear it
   on failure), with a fork test that input sent right after the Snapshot reaches the pane.
   Protocol stays 22. Bump the pin.

The protocol-ack design is retired. If acks are ever wanted (for the Unix live update), the
review's shape applies:
- an unknown session drops input that already went out, never resends it;
- the session rides in the hello;
- the server counts plain `Input` frames under the slot mutex;
- the record moves with the handoff;
- the latest ack is sent again after lane resets;
- the 23 → 22 downgrade keys on `Welcome.version`, cached per port.

## As built

- **Fork:** `keitora-145` at `e628011` (the fix `4036fec`, its review fix and a cleanup). The input slot opens before the
  subscribe Snapshot is queued and is cleared if the subscribe fails. A lane whose writer is gone
  now fails the subscribe (`Unavailable`), instead of leaving the client as a controller with no
  subscription and an open input path. The pin moves to the fork commit (protocol still 22).
  The facts above that name the `f39ce424` pin and input dropped "around a registration"
  describe the fork before this change.
- **Client:** `TrySend::Partial` is renamed `TrySend::InFlight`.
- **Seen, not fixed (pre-existing in the fork):** the headless test server names its temp
  socket folder from the process id and a nanosecond timestamp. Two tests running in parallel
  on Windows can collide, and a bind then fails ("bind test listener").
