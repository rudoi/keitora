# 0135 — keitora-stream flakes under whole-workspace load

Task #135. Two keitora-stream tests fail under heavy load and pass alone.

## Reproduction

Load is made only of our own binaries: 40 copies of the `fault_mix` test binary looping
(`load.sh`, scratchpad), on a 32-thread machine, while the target tests run repeatedly.

- `stream_rules::input_whose_lane_write_fails_is_sent_after_the_next_snapshot`: 0 of 60 under that
  load (the window is a few instructions wide), but **deterministic** once the writer is descheduled
  at the right point (see below): "timed out waiting for the input sent again".
- `fault_mix::screen_matches_the_server_after_any_fault_mix`: under that load it failed 2 of 3 runs,
  on the closing guard `resyncs > SEEDS && reconnects > SEEDS / 2` (183 resyncs, 59 reconnects), a
  third load-sensitive failure the task did not list. "Work appeared after the stream settled" is
  **deterministic** once the stream's own Snapshot request reaches the server late (below).

## Root causes

### 1. A reconnect can overtake the writer: input lost or reordered (product bug)

`writer_loop` sends lane input on whatever link is live *when the writer gets to it*, and a failed
lane send closes the link *before* putting the input back. `on_snapshot` flushes the pending input
on the reader thread as soon as the new link's Snapshot lands. Under load the reader can do all of
link-down, reopen, Snapshot and flush between the writer's failed send and its requeue:

1. `b` fails on the lane; the link closes; the writer is descheduled before `requeue_input(b)`.
2. The reader reconnects; `on_snapshot` flushes the pending input — empty, `b` is not back yet.
3. The writer requeues `b` (it now waits for a *later* Snapshot that never comes) and routes `c`,
   still in the lane for the dead link, to the new live link.

The server gets `ac`; `b` is stuck. In production it is lost or sent out of order, after a link drop
under load. Reproduced deterministically by a `FlakyLink` mode (`Fail::LaneSlowly`) whose failing
lane send returns only after the reconnect's Snapshot.

**Fix (ordering through the lane, no timing):**
- Lane input goes only on the link it was queued for while that link is still live; otherwise it
  goes back to the pending input, after what came back before it.
- A failed write puts the input back (and any input behind it in the same batch) *before* closing
  the link.
- `on_snapshot` sends the pending input inline only when the lane is empty (nothing in flight can
  come back). Otherwise it queues `WriterCmd::SendPending(link)` behind the lane's work, so input the
  lane hands back joins the pending input first, and everything goes out in typed order.

### 2. "Settled" did not mean quiet (test harness), and a load-sensitive guard

After a `Resize` event renumbers history the stream asks for a fresh Snapshot itself
(`renumber_history`); a resync does too. That request sits on the writer lane. The test's settle
check (`Idle`, connected, the screen's last Snapshot is the server's, bytes match) can pass while the
request is still on its way; the server's answer then lands as `Changed { more: false }` on the
"nothing more" pump. Under load the writer is late, so the window opens. Reproduced deterministically
with a port that delivers Snapshot requests 20 ms late plus a quiet wait before the final pump.

This is not a product bug: the stream is not quiet while it waits for a Snapshot it asked for.

**Fix:** `StreamDiagnostics::awaiting_snapshot` (true while the stream waits for a Snapshot: after
a link opens, after a resync, or after it asked for one), and the settle check requires it false.
It is also useful on the perf overlay next to `resyncs`. The property is unchanged and the check is
stricter: the late-ask variant also waits twice the delay before asserting nothing more arrives.

**The closing guard** checked that faults "really happened" with client-side counter thresholds.
Recoveries coalesce by design (`count_recovery` counts one per Snapshot awaited), so a slow reader
folds several faults into one: purely scheduling. Replaced with a deterministic count of injected
faults (gap, overflow, restart) from the seeded script, plus "the stream did recover at least once
and reconnect at least once". The per-seed property, which is what proves recovery, is untouched.

## Bounds

No `wait_until` bound is raised: neither failure was a slow-but-correct wait.

## Tests

- `input_whose_lane_write_fails_keeps_its_order_when_the_reconnect_wins` (red before, green after).
- `screen_matches_the_server_when_the_stream_s_requests_arrive_late` (red before, green after).
- Unit coverage in `stream.rs` for `awaiting_snapshot` transitions.
- Load runs of both original tests and the fault mix, before and after.

## Complexity

Small: one crate (`gpui/stream`), stream.rs, lib.rs and three test files.

## Refine cycle 1 — binding revisions

An adversarial review (opus, read-only) checked the proposal and the working-tree fix against the code.

1. **Root cause 1 and its fix confirmed** across the listed interleavings (input typed while down,
   inline `Failed` requeue, `Partial` + `Flush`, a `SendPending` whose link drops again, two reconnects
   in a row, `requeued` reset, the stream ending, `addr_eq` identity). No input can be stuck pending on
   a live link: every requeue either closes the link or happens while a `SendPending` is ahead.
2. **"Loses nothing" was too strong.** (a) Lane input now always comes back through the pending queue
   when its link dies, and `requeue_input` dropped anything over the 64 KiB cap, so a paste over 64 KiB
   queued for a dying link would now be lost where it used to be re-routed. **Binding:** requeued input
   was accepted once and is never dropped for size; the cap still bounds new input typed with no link
   (`SendError::QueueFull`). The lane bounds what can come back. (b) The rest of a `Partial` write is
   lost if its `Flush` fails: pre-existing, recorded as a follow-up.
3. **`awaiting_snapshot` was not enough (blocking).** Any Snapshot clears `snapshot_asked`, so an
   `Overflow` Snapshot can land before a slow request's `Requested` one. Counting asks does not work
   either: a server lane reset drops an undelivered `Requested` Snapshot (it did, seed 162). **Binding:**
   `StreamDiagnostics::awaiting_reply` (no Snapshot yet on this link, its own request until any
   Snapshot, a renumbering Snapshot owed, or a history chunk in flight) **and**
   `StreamDiagnostics::lane_pending` (messages on the writer lane not written yet). The fault mix
   settles only when both say quiet: a request still on the lane has not reached the server, and the
   test server answers on receipt.
4. **The closing guard was weakened by the first draft.** **Binding:** each seed records the gaps,
   overflows and restarts it injected while a link was open, and asserts its own recoveries
   (`resyncs + reconnects ≥ 1` after any such fault; `reconnects ≥ 1` after a restart); the script
   starts on an open link; the totals assert most seeds were faulted (> 3/4) and restarted (> 1/2) on
   open links. Total resync counts are not bounded: how many faults one recovery absorbs is scheduling.
5. **`Fail::LaneSlowly` was not deterministic** (opens ≥ 2 plus a sleep). **Binding:** it holds the
   writer until the stream's wake count moves (the reconnect's Snapshot is the only wake after the
   test's last pump), with no panic on the writer thread.
6. **Another load-sensitive test:** `input_goes_inline_only_behind_an_empty_lane` slept 20 ms before
   expecting an inline write. **Binding:** it waits for `lane_pending == 0`.
7. Sleep-then-assert-nothing-happened checks elsewhere in `stream_rules` can only pass falsely under
   load, never fail: recorded, not changed.
8. Unit coverage added in `stream.rs`: the Snapshot's inline vs `SendPending` flush, `is_live`,
   `take_pending_input`, `awaiting_reply`, and requeue over the cap.

The design changed (the diagnostics and the guard), but the second shape is what the review asked for
and was checked against seed 162 and the late-ask variant; one cycle.

## Implementation note — the settle signal, revised

Under load the late-ask variant still failed with `awaiting_reply` + `lane_pending`: two Snapshot
requests were out (a renumber ask, then a resync ask), the first answer cleared `snapshot_asked`, and
an identical second answer (same offset, same reason, same bytes) landed after the settle. The stream
cannot know whether a request will be answered (a server lane reset drops an undelivered answer, as
seed 162 showed), so it should not claim to: `awaiting_reply` was removed.

The settle signal moved to the test server, which can know: `MemServer::quiet()` is `Some(n)` while
the client has taken all `n` messages of the open link and is blocked waiting for the next. The fault
mix settles when `quiet()` reads `Some(n)`, the writer lane is empty, and `quiet()` reads `Some(n)`
again: nothing reached the reader in between, so it did not run and queued nothing for the writer; the
writer had handed the server everything (and the server answers on receipt). Only then is an idle pump
final. `lane_pending` stays in `StreamDiagnostics` (writer backlog; the inline-rule test waits on it).

Load results after the fix (40 copies of our own `fault_mix` binary looping as load): late-ask 0/12,
fault mix 0/6, both lane-input tests 0/40 each, inline rule 0/40. Before: late-ask 8/12 failing with
the client-flag signal, fault mix 2/3 on the old guard.

## Quality pass — outcomes

`/code-review high` and `/simplify` (four angles) over `gpui-poc...HEAD`.

Fixed:
- **One flush path (simplify, altitude).** The first Snapshot always sends waiting input through the
  lane (`SendPending`), behind whatever the lane holds; nothing is queued when nothing waits and the
  lane is empty. The inline-when-empty branch is gone.
- **Requeued bytes vs the typed-input cap (review).** Requeued input no longer counts against
  `PENDING_INPUT_CAP`, so a large requeue does not refuse every keystroke during the reconnect.
- **`MemServer::quiet` names its link (review).** Two equal readings cannot come from two links.
- **`Fail::LaneSlowly` signal (review).** It waits for the second link to be open with its Snapshot
  taken (`quiet()` on link 2), not for the coalesced wake.
- Docs: `SendPending`; the writer loop now states the remaining partial-write loss.
- Test helpers: one lane-backed state builder; `Fail::is_lane`.

Skipped, with reason:
- **Partial write + failed flush loses the rest of an input (review, pre-existing).** Requeueing it
  whole would duplicate the part the transport took; fixing needs the transport to report what it
  wrote. Follow-up.
- Generic delegating test `Link` wrapper for the three test wrappers: each overrides a different method
  with different behaviour; a shared wrapper would hide that.
- `bytes.clone()` per lane input before `send`: pre-existing; removing it needs `Link::send` to hand
  the message back on failure (a port-trait change).
- `requeue_input` per item is O(n) per insert: batches are typed inputs, small.
- `MemServer::quiet()` "test-only API on a production type": `MemServer` is the crate's scripted test
  server, not a transport.
- A stream-side quiescence signal: the stream cannot know whether a request will be answered (see the
  implementation note); the test server can.
- Per-seed fault bookkeeping arms, eager failure diagnostics, the late-ask 40 ms quiet wait: test-only
  and cheap (~2.6 s); the wait is the stricter check.
