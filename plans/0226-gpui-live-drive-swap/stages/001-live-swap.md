# 001: drive swap on live lanes

## Goal
With the drive permission and the LiveAgents proof (both always on under Main), a driver's swap on a live lane runs as it
does on a sandbox. The row goes `pending_confirm` while the app confirms, then `running` while the app's live transfer runs.
It resolves with the transfer's outcome in the user's own task store, opened only with `open_existing`. Without LiveAgents a
live swap is refused at once as today. Without drive the row is untouched.

## Implementation (proposal: scope items 1–8)
- **Judge** (`flows/drive_live.rs`):
  - Add `Facts.flows`, filled in `decision` from `state.guard.require_flows("swapping a worktree")` answering
    `FlowHome::Live`.
  - For `Parsed::Swap`, `judge` gives:
    - `Refuse(NO_SWAP)` without flows;
    - `Wait("waiting for an agent in @wt's {OWN_SHELL}")` without an agent;
    - else `Take`. Hooks are not checked for a swap.
- **Serve** (`flows/drive.rs` `serve_live_project`): `Pre::Swap` claims the row like any `Take`. That is
  `live_drive_open()`, then `drive_request_begin`, then `claims.add`. It then calls `drive_swap::start`.
  - `Some(outcome)`: settle and forget the claim as today.
  - `None`: skip both; the waiter owns them.
  - Keep `decide`'s swap arm as the unreachable fallback.
- **Waiter store** (`flows/drive_swap.rs`):
  - Replace `Waiter.db` / `SwapGuard.db` with a store handle that opens:
    - on a sandbox, `open_drive_writable` (the store from `guard.drive_db`);
    - on live, `drive_live::open_store` (the store from `drive_db_by_name`).
  - Use it in `report` (resume), `applied` (`drive_restore_awaiting_turn`) and `settle`.
  - On live the guard also holds the `Claims` file. After `settle` it forgets the id only if the row reads neither `running`
    nor `pending_confirm`.
  - `start` learns which home it is on from `require_flows`, not from `sandbox_root()` alone.
- **Antigravity.** On a live home, `start` calls `guard::refuse_live_antigravity(to)` before `swap_refusal`. The row is
  refused with `LIVE_ANTIGRAVITY`, and nothing is asked or written. Don't add a second Antigravity check anywhere else.
- **Vet before asking.** Add `flows/transfer.rs` `pub(crate) fn live_ready(state, project, worktree, to) -> Result<(),
  BackendError>`, which runs `live_env`'s checks for `Mode::Transfer { to }` (no registry marker, no hold). `start` calls it on
  live before `drive_request_await_confirm`, and refuses the row with its message.
- **Writer gate at OK.** In `report`, a first `Accepted` on a live waiter checks `state.home().live_drive_open()`. If it is
  shut, send `Refused(<app running text>)` to the waiter and answer `Unavailable` with it, so the app starts nothing. Add the
  text beside `drive_live::APP_RUNNING`.
- **Leftovers.** `Claims::sweep` refuses a recorded id whose row is `running` or `pending_confirm`.
- **Wording.** `NO_SWAP` (`flows/drive_serve.rs`):
  - Preview: "the preview swaps on your real projects only with Launch agents on live lanes on";
  - Main: unchanged.

  Keep `wording_tests.rs` green.

## Validation
- `drive_live` unit tests:
  - `judge` with `flows` on and off, with and without an agent;
  - hooks ignored for a swap;
  - `what_can_never_be_served_is_refused_even_with_no_agent` updated;
  - the `Claims::sweep` change.
- `sessions/live_flow_tests.rs`: extend `Opts` with `drive: bool`, which grants the drive permission and a temp `status.db`
  path (missing), binds a driver and gives the lane an agent on the `FakeHost`. Add a small `file_swap` / `ask` helper like
  `sessions/tests.rs`'s `ask_swap`. The cases:
  - Claude → Codex:
    - the ask arrives and the row is `pending_confirm`;
    - `Accepted` makes it `running`;
    - `transfer_worktree` runs with the vetted Codex and only the lane's cli/ids change in the registry;
    - `Applied` makes it `applied` with `{"provider":"codex"}`, and the claims file no longer holds the id.
  - Codex → Claude: after the swap, `inject_handoff_summary` types only the summary into the relaunched lane.
  - A cancel (`Refused`) resolves refused with the text, and the claim is forgotten.
  - `--to agy`: refused with `LIVE_ANTIGRAVITY`, no `DriveSwap` event, and the registry byte-identical.
  - A launcher that finds no Codex: refused with its reason, with no ask.
  - Drive without LiveAgents: `NO_SWAP` at once. LiveAgents without drive: the row stays pending, unnoted.
  - An app holding `status.db` (reuse `tasks_tests.rs`'s `app_holds` shape):
    - before the claim, the row is untouched;
    - after the ask, `Accepted` errors, the row is refused with the app-running text, and no transfer ran.
  - A bare-shell lane: the row is noted waiting and never claimed.
  - Leftovers: a recorded `pending_confirm` id is refused `LEFTOVER` on the next run's first pass, and an unrecorded
    `pending_confirm` row is untouched.
  - `Opts { main: true, .. }`: a confirmed swap completes the same way.
- Regression: the sandbox swap tests in `sessions/tests.rs` and `flows/tests.rs`, #199's live drive tests in `tasks_tests.rs`,
  and #193's `live_flow_tests.rs` all pass unchanged.
- backend-real lib and integration tests; clippy (also the main-identity build) and fmt.

## Commit
`feat(gpui): serve drive swaps on live lanes through the app's confirm`
