# #0172 GPUI real backend: dispatch types into a running session

## Problem

`dispatch_apply` on the GPUI real backend (`gpui/backend-real/src/tasks.rs`) only reserved
the task and answered `dispatched: false` plus "queued", even on a sandbox whose sessions run
on the sandbox's own herdr server. The desktop app types the task into an idle session.

## Scope

The sandbox path only (`--backend real --sandbox <dir>`). The live home is untouched: off a
sandbox `writable_store` still refuses before anything else runs, and the gate below never
lets a non-sandbox lane type (`FlowGuard::require_sandbox`). No live-home launch or
managed-server code was changed (that is #0167's area).

## What was ported, and from where

Source of truth: `src-tauri/src/dispatch.rs` (board mode, `ApplyMode::Board`).

Moved into `crates/keitora-tasks/src/dispatch.rs` (shared, unit-tested) and used by both apps:

| Shared item | Was in the desktop app as |
|---|---|
| `collapse`, `default_line`, `render_steps` | the same functions |
| `inject_steps(steps, inter_step, write)` | `inject_steps` over `PtyBackend::write_line` (now a thin wrapper) |
| `injection_outcome(delivered, sent_any, wt, detail) -> Injection` | `injection_outcome` over `WriteLineOutcome` (now a thin wrapper) |
| `SUBMIT_DELAY` (60 ms), `INTER_STEP_DELAY` (80 ms) | the same constants |
| `TERMINATED_DETAIL` | the literal in `injection_detail` |
| `transfer_refusal(wt)` | the literal in `transfer_refusal` |

Already shared and reused: `interpolate`, `queued_reason`, `unknown_worktree_refusal`,
`already_dispatched` (through `dispatch_reserve`).

The GPUI dispatch (`gpui/backend-real/src/tasks.rs`) follows the desktop app's order:

1. Unknown worktree: refused (`NotFound`) before anything is reserved.
2. Lane mid-transfer (the backend's own `TransferRegistry`): refused with the desktop app's
   wording before the reserve.
3. The lane is read before the reserve (`dispatch_gate`). It types only on `Go`: a live
   binding on the sandbox's server, a confirmed row (`stale` false), the agent `present`
   (not `starting`), state `idle`, and no dispatch still settling into it. These are the
   desktop app's send-gate verdicts as the GPUI app can see them: `NoSession`/offline,
   `Stale`, `Starting`, `NotIdle`, `SendSettling`. The GPUI session rows have no `settled`
   or `interactive_ready` fields, so `Unsettled` has no counterpart.
4. `dispatch_reserve`: `AlreadyDispatched` answers `dispatched: true, "already dispatched"`
   and types nothing; store refusals (blocked, finished, held elsewhere) are errors before
   any write.
5. `Go`: the steps for the worktree's CLI (the registry's, the same one the launch ran) are
   rendered and typed one submitted line each through `State::panes.write_line`, the
   sessions' only typing seam, which writes only into a pane running the worktree's vetted
   per-CLI fake. The result maps through `injection_outcome`: delivered or partial is
   `dispatched` (the reason names a partial inject), a clean miss is `queued` with
   "`<wt>: reserved — could not inject (<detail>)`".
6. Anything else: `queued`, reason `queued_reason(wt, terminated)` ("`<wt> busy — reserved`"
   or "`<wt> is terminated — reserved`").
7. The audit row (`dispatched` or `queued`, with the write's detail) is best-effort; once
   reserved the answer is never an error.

The send-settle hold: after a delivered dispatch the lane is held (`SendHolds`) until the
agent's hook row moves off the one read when it was typed (state or heartbeat), or 30 s
(the desktop app's `SEND_SETTLE_TIMEOUT`). A later dispatch queues meanwhile. The desktop app
releases on herdr's `state_change_seq`; the GPUI app has only hook rows.

Atomicity: the desktop app holds `DispatchGate` across reserve, inject and log. GPUI writes
run one at a time on the backend's worker, which gives the same critical section.

### CLI dispatch requests (added to scope)

`keitora task dispatch` writes `dispatch_requests` rows (`crates/keitora-cli/src/main.rs`);
the desktop app serves them in `run_dispatch_requests`, triggered from `pipeline.rs`. With only
the GPUI app running they used to expire. Now ported, on a sandbox only:

- Trigger: every poll tick (and the tick after each board write), on the backend's worker,
  so a request can't race a board dispatch. A filed row moves no revision the poll reads,
  so it isn't gated on one. For each registered project with a committed `keitora.toml` and
  a SQLite store, the DB is opened read-only first; only one with a pending row is opened
  writable (checked inside the sandbox).
- Expiry: `dispatch_requests_expire(REQUEST_MAX_AGE_SECS = 600)` per pass, as the desktop
  app; the store words the reason ("expired: no running Keitora app picked it up in time").
- Claim: `dispatch_request_begin` compare-and-set, oldest first; a row someone else took is
  skipped. A panic applying a claimed row resolves it refused ("could not serve the
  request") rather than leaving it `running`.
- Apply in `Mode::Request`, shared with the board path: the transfer refusal, then the gate,
  then `gated_request_refusal` (shared `request_refusal`, then a stale lane as
  `stale_refusal(wt, "down")` and an unready one as `not_ready_refusal`, the desktop app's
  words), all before anything is reserved. A send that misses undoes the reserve
  (`release` + a `released` / "nothing was sent" audit row) unless the card was already
  queued on that lane; the reason is `request_miss_reason`.
- Answer: `request_outcome` (shared): `applied` with the reason (empty, or
  "already dispatched"), else `refused` with it; `dispatch_request_resolve` writes the row.
- Off a sandbox (the live home) nothing is served: rows stay pending and expire through the
  CLI, as before.
- The status publishing the CLI's timeout diagnosis reads (status.db) is a separate task;
  nothing here assumes it is absent.

Shared items added to `keitora_tasks::dispatch` for this: `REQUEST_MAX_AGE_SECS`,
`request_refusal`, `stale_refusal`, `not_ready_refusal`, `request_miss_reason`,
`request_outcome`. The desktop app now calls them.

Where the GPUI gate differs: its stale link is always named "down" (its rows go stale only
when the sandbox's server isn't confirming them), and it has no "settling" (unsettled) hold.

## React parity

The UI needed no change. `gpui/model/src/board_dispatch.rs::classify_dispatch` already
matches `src/lib/useDispatchActions.ts::classifyDispatch`: a dispatch that is not
"already dispatched" is `Injected` (the card's "dispatched → @wt" line, as
`TaskCard.tsx`); not dispatched is the toast "Queued #<id> — @<wt> busy"; an idempotent
re-apply is a no-op. The mock backend already injected on an idle lane and words its queued
reasons the same way, so its answer was left as is.

## Tests

- `keitora-tasks` (`dispatch::tests`): default line wording, control-char collapse,
  configured steps in order, blank steps dropped, all-blank fallback, the step loop (every
  step in order; stops at the first failure; `sent_any`), `injection_outcome` (delivered,
  partial, clean miss with the terminated detail), the mid-transfer wording. The desktop
  app's render tests moved here; its loop and outcome tests still run against its wrappers.
- `keitora-ui-backend-real` (`tasks::tests`): the gate per session state (idle, busy,
  waiting, offline, no running session, stale, starting, settling), the settle hold (lane
  and project scoped, released by a hook write, a fresh heartbeat, or the timeout), the
  detail. Over the fake host on a sandbox: an idle running lane gets the default line and
  Enter typed and logs `dispatched`, a re-apply types nothing; configured steps are typed one
  submitted line each; busy, starting and not-running lanes queue and type nothing; a
  terminated lane is named; a write the panes refuse leaves it queued with the refusal as
  detail; a second dispatch waits for the first one's turn, then a queued card is sent once
  the lane is idle again; refusals (unknown lane, blocked task, mid-transfer) reserve, log
  and type nothing.
- `gpui/backend-real/tests/sandbox_dispatch.rs` (gated on `KEITORA_TEST_HERDR_BIN`): the
  pinned keitora-herdr through `SandboxServer` from an env without `HERDR_*`, the real
  backend launching our `keitora-sandbox-fake` as `claude`, the hook row written idle, a
  board dispatch. The line and its `\r` reach the fake's `claude.input` exactly once, the
  fake echoes it, and the board shows it sent. Then a second lane is launched and its hook
  written idle, a `dispatch_requests` row is filed as the CLI files it, and one poll tick
  answers it `applied` and types its line and `\r` into the fake, which echoes it. The
  stopped server's Job is empty with its PID gone.
- Requests, `keitora-tasks`: `request_refusal` order (worktree, task, session), the stale and
  not-ready wording, `request_miss_reason`, `request_outcome`, the 600 s max age (the store's
  own tests cover expiry and the claim's compare-and-set).
- Requests, `keitora-ui-backend-real`: `gated_request_refusal` per gate (offline, busy,
  stale, starting, settling) after the task's and worktree's own refusals. Over the fake host
  on a sandbox: a request to an idle running lane is typed and applied, taken once, refused
  while its send settles, then applied "already dispatched"; busy, not running, unknown
  worktree, blocked task and starting lanes are refused with the desktop app's words and
  reserve nothing; a send that misses releases the reserve (`released`, "nothing was sent")
  or leaves a card already queued there; a row older than 600 s expires unprocessed; a
  live-shaped (unsandboxed) home leaves the row pending.
