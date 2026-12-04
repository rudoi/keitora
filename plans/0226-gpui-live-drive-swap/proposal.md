# #226 — GPUI: drive swap on live lanes (real projects, main identity)

Branch `llm/andrew/keitora/0226-gpui-live-drive-swap`, from gpui-poc bcc50465 (#193 landed).

Paths: `be/` = `gpui/backend-real/src/`, `flows/` = `be/flows/`, `app/` = `gpui/app/src/`, `core/` = `crates/keitora-core/src/`,
`tasks/` = `crates/keitora-tasks/src/`.

## Goal
A driver's `keitora swap @wt --to codex|claude` on a live lane is served the way #200 serves it on a sandbox: the row is held as
`pending_confirm`, the app shows its confirm, and on OK the app runs its transfer, which on a live lane is #193's live transfer.
The row then resolves with the transfer's outcome. This needs both permissions a live swap touches:
- the drive permission (#199) to claim and resolve the row;
- the LiveAgents permission (#193's `LiveFlows`) to run the transfer.

Under Main both come from #214's `LiveOptIns::all()` (`app/real_projects.rs:100-115`). The live gate the relaunch passes is
`Build::gate_policy` (`app/real_projects.rs:88-94`), carried into the backend as `LivePermissions.gate` (`be/real.rs:132-139`),
so it is `AfterCutover` under Main and `Shared` under the Preview. In the Preview each permission stays its own Settings switch.

Nothing new is built for the transfer itself or for the confirm. This task removes the live refusal and gives the swap waiter
a live store.

## Where live swap is refused today
Three places refuse a live swap, all with `NO_SWAP` (`flows/drive_serve.rs:37-41`):
- `drive_live::judge`, `Parsed::Swap` → `Live::Refuse(NO_SWAP)` (`flows/drive_live.rs:77`), before the agent check. A live swap
  never reaches `pre`.
- `serve_live_project`, `Pre::Swap` → `refused(NO_SWAP)` (`flows/drive.rs:290`). This is a backstop.
- `decide`, `Parsed::Swap` off a sandbox → `NO_SWAP` (`flows/drive.rs:336-343`). This one is unreachable.

`drive_swap::start` (`flows/drive_swap.rs:137-224`) is sandbox-only in two ways:
- it takes the task store from `state.guard.drive_db` (`:165`), which calls `require_sandbox` (`flows/guard.rs:607-616`);
- every write on the row goes through `open_drive_writable`, which is `LocalStore::open` and can create or migrate the store:
  - `report`'s resume (`:120`);
  - `applied`'s `drive_restore_awaiting_turn` (`:262`);
  - `SwapGuard::settle` (`:340`).

On real projects the user's store must only be opened with `drive_live::open_store` (`open_existing`, `flows/drive_live.rs:169`).

## What a live swap reuses (unchanged)
- **The confirm and its event path.** These already work on any home:
  - The store announces itself with `drive_swaps_confirmed_here` (`app/pane_overlay_store.rs:154`, `be/real.rs:2930`).
  - `Event::DriveSwap` opens the confirm (`app/pane_overlay_store.rs:275-306`).
  - The app reports `Accepted`, then `begin(.., Transfer)` (`:308-321`).
  - The transfer's `TransferEffect::Report` reports `Applied`/`Refused` (`:528-540`) through `drive_swap_report` (`be/real.rs:2936`).
- **The live transfer (#193).** The app's `begin` calls `RealBackend::transfer` (`be/real.rs:2231-2253`), which:
  - takes the `require_flows` gate (`flows/guard.rs:335-340`) → `FlowHome::Live`;
  - calls `refuse_live_antigravity(to)` (`flows/guard.rs:98-105`);
  - calls `flow_transfer::spawn`, whose `take` → `live_env` (`flows/transfer.rs:173-246`) vets the target and holds the launcher's
    Codex (`vet_live_codex`).

  The run then goes:
  - `live_transfer_home` (`flows/guard.rs:531-560`) supplies the filtered `ChildEnv::Exact` and the scratch under data;
  - the registry is written through the narrow compare-and-swap (`persist_worktree_cli_narrow_at`, `core/transfer/persist.rs:47`,
    over `tasks::try_update_shared_at`);
  - Codex → Claude admits the summary inject (`admit_handoff`, `flows/transfer.rs:362-377`; `inject`, `:403-436`).
- **The waiter** (`flows/drive_swap.rs`):
  - the timeouts: `SWAP_CONFIRM_TIMEOUT` 300 s, `SWAP_RUN_TIMEOUT` 420 s;
  - `NO_CONFIRMER`;
  - the busy slot;
  - the `SwapGuard` cleanup;
  - the deadline lock;
  - `swap_refusal` (`:369-382`);
  - the `{"provider": …}` result.
- **The CLI.** It already polls `pending_confirm` through to the outcome (`crates/keitora-cli/src/drive.rs:1302-1322`).

## How a swap differs from a plain transfer
- **The row (status.db and the project's task store).** A plain transfer has no row. A swap's row goes
  `pending` → `running` (`drive_request_begin`) → `pending_confirm` (`drive_request_await_confirm`, `tasks/drive_store.rs:1176`)
  → `running` (`drive_request_resume`, `:1193`) → `applied`/`refused`.
  - On live, every write must use `open_existing`.
  - Every claim must go through #199's `Claims` file (`flows/drive_live.rs:175-251`).
  - The claim must be taken only while `Home::live_drive_open()` (`be/real.rs:392-394`): the permission, plus no Keitora app
    holding the user's `status.db`.
- **Expiry and leftovers.** Live runs no expiry (#199 R4), so nothing ages out a live `pending_confirm` row except the user's
  own Keitora app (`drive_requests_expire`, `DRIVE_CONFIRM_MAX_AGE_SECS` = 360 s, `tasks/drive.rs:70`) or the preview's own
  leftover sweep. That sweep, `Claims::sweep`, refuses only `running` today (`flows/drive_live.rs:244`).
  - `serve_live_project` forgets a claim once the row is "not running" (`flows/drive.rs:314-321`). It would forget a swap's
    claim while the row sits in `pending_confirm`.
- **The waiter's timeouts.** Unchanged: the 300 s confirm fires before the 360 s store expiry, as on a sandbox.
- **The report back to the driver.**
  - `applied` with `{"provider": "<config key>"}` and `drive_restore_awaiting_turn` cleared;
  - or `refused` with the app's text, or the waiter's.

  Both are recorded in the user's store on live.

## Scope
In (all in `gpui/backend-real`, plus a wording test):
1. **The live judge admits a swap.** `Facts` gains `flows: bool`: the home holds `LiveFlows`, i.e.
   `require_flows(..)` answers `FlowHome::Live`, read in `decision` (`flows/drive_live.rs:94-131`). `judge` for `Parsed::Swap`:
   - `!flows` → `Refuse(NO_SWAP)`, as today;
   - `!agent` → `Wait("waiting for an agent in @wt's shell")` (Q2);
   - else `Take`. Hooks are not required: a swap waits for no turn.
2. **`serve_live_project` starts a swap** (`flows/drive.rs:265-322`). `Pre::Swap` (`:290`) becomes a claimed swap, as
   `serve_project` does on a sandbox (`:194`, `:204`):
   - `begin`, then `claims.add`, then `drive_swap::start`;
   - `None` means the waiter owns the row *and the claim*: no `settle`, no `claims.remove` here.
3. **A live swap store for the waiter.** `drive_swap::start` takes the store as either:
   - the sandbox's `guard.drive_db` + `open_drive_writable`;
   - or, on live, `drive_db_by_name` + `drive_live::open_store`.

   The waiter, `report` and `SwapGuard` all open the store that way. A small `SwapStore { db, live }` with `open()` is enough.
   On live the guard also carries the `Claims` file. It forgets the claim only after `settle`, and only once the row has left
   `running`/`pending_confirm`.
4. **Antigravity stays refused through `refuse_live_antigravity`.** On a live home, `start` calls
   `refuse_live_antigravity(to)` before `swap_refusal`, and the row is refused with `LIVE_ANTIGRAVITY`. #225 lifts it
   there and in `transfer` at once. A swap *from* Antigravity keeps `swap_refusal`'s "can't carry context" (Q5).
5. **Vet before asking (Q3).** On live, before `await_confirm`, `start` runs the same check `live_env` runs: the target's
   `exe_for` and, for a transfer, `vet_live_codex`. A failure refuses the row with the launcher's reason, so the human is never
   asked to confirm a swap that can't run. Expose it from `flows/transfer.rs` as `pub(crate) fn live_ready(state, project, wt,
   to)`. The transfer still vets again when it runs.
6. **The writer gate at OK (Q4).** In `report`, a first `Accepted` on a live swap re-reads `live_drive_open()`. If a Keitora
   app now holds `status.db`, it refuses with `APP_RUNNING`'s swap twin ("your Keitora app is running: swap there"), the row
   is resolved refused, and the app starts nothing. The run phase does not re-check.
7. **Leftovers.** `Claims::sweep` refuses a recorded id that is `running` *or* `pending_confirm` (`LEFTOVER`). It is still
   limited to ids this preview recorded.
8. **`NO_SWAP` wording.** It is now only the refusal without `LiveFlows`. In the Preview it names the missing switch ("the
   preview swaps on your real projects only with Launch agents on live lanes on"). Under Main it stays "Keitora can't swap on
   your real projects". Update `wording_tests.rs:19` if needed.

Out:
- The app (`pane_overlay_store`, the dialog): it is unchanged. The confirm already names the project, the driver and the cost.
- The transfer, switch, inject and narrow write (#193): reused as they are.
- Antigravity on live (#225).
- Live `reset` / `wake` (still `NO_RELAUNCH`).
- A transcript preview in the confirm.
- Injecting the summary when the human is on another project. `inject_when_idle`'s active-project rule is #200's and the same
  on sandboxes.
- The CLI.

## Design notes
- **Two permissions, one row.** The drive permission decides whether the preview may touch the row at all, as today: the
  `judge` → `Leave` rules are unchanged, and so is `live_drive_open` before each claim. `LiveFlows` decides whether the swap is
  served or refused. A home with drive but not LiveAgents refuses a swap at once with `NO_SWAP` (#199's behaviour). A home
  with LiveAgents but not drive never touches the row.
- **Main identity.** Nothing branches on the build in the swap path:
  - `LiveOptIns::all()` mints both permissions;
  - the relaunch after the transfer passes the live gate the build carries (`AfterCutover`), through #184/#193's
    `session_restart`;
  - the `status.db` writer gate still applies, since under Main it guards against a still-running Tauri app. `live_update_refusal`
    (`be/real.rs:405-411`) is Preview-only; the drive gate never was.
- **Claim lifecycle.**
  - `serve_live_project` records the claim before `start`.
  - When `start` returns `Some(refusal)`, the serve loop settles the row and forgets the claim as today.
  - When it returns `None`, the `SwapGuard` owns the claim. It forgets the claim after it settles the row, so a crash
    mid-swap leaves the id for the next start's sweep.
  - The Tauri app's own expiry can also resolve a stuck `pending_confirm` row (360 s); the waiter's later `settle` then fails
    benignly ("already refused") and only logs.
- **Store opener.** On live, `open_drive_writable` is never called on the user's store. The flows-source scans and the
  `disallowed_methods` allowance stay as they are; the live opener is `drive_live::open_store`.
- **No new permission, no new event, no model change.** `Event::DriveSwap`, `SwapReport` and `drive_swap_report` are #200's.

## Tests (no real CLI, no live herdr)
`be/sessions/live_flow_tests.rs`'s `Live` rig gains a `drive` option:
- the drive permission beside LiveAgents;
- `status: true`, so the user's `status.db` is a missing temp file;
- a bound driver;
- an agent lane on the `FakeHost`.

The scripted Codex (`flows/fakes.rs`) and the lane launcher fake run nothing real. The cases:
- **Claude → Codex.** A live swap goes `pending_confirm` and `Event::DriveSwap` carries its fields. `Accepted` returns the row
  to `running`. The app-side transfer (`transfer_worktree`, as the app's `begin` calls it) runs the vetted Codex, the narrow
  write changes only the lane's cli and ids, and `Applied` resolves the row `applied` with `{"provider":"codex"}`.
  `awaiting_turn` is cleared and the claim is forgotten.
- **Codex → Claude.** The same flow, then the summary is typed into the relaunched lane only.
- **Cancel.** `Refused` resolves refused with the text and the claim is forgotten.
- **Antigravity.** `--to agy` is refused with `LIVE_ANTIGRAVITY`, no ask is sent, and the registry is byte-identical.
- **A target the launcher refuses** is refused with the launcher's reason before any ask.
- **No LiveAgents** (drive only): refused `NO_SWAP` at once. **No drive** (LiveAgents only): the row is untouched.
- **A Keitora app holds `status.db`:**
  - before the claim: untouched;
  - between ask and OK: `Accepted` errors, the row is refused with the app-running text, and no transfer starts.
- **A bare shell lane:** the row waits, noted and unclaimed.
- **Leftovers.** A recorded `pending_confirm` id is refused `LEFTOVER` at the next start. Another app's `pending_confirm` row
  is untouched.
- **Main.** With `Opts { main: true }`, the confirmed swap runs the same way (`AfterCutover`).
- **Unit tests.** `drive_live::judge` with the new `flows` fact: a swap is `Refuse(NO_SWAP)` without flows, `Wait` without an
  agent, and `Take` otherwise, with hooks ignored. The existing `what_can_never_be_served_is_refused_even_with_no_agent` moves
  to this behaviour.
- **Regression.** The sandbox swap tests (`be/sessions/tests.rs:1961-`) stay green unchanged.

## Complexity
**Medium.** It is backend-only: `drive_live.rs`, `drive.rs`, `drive_swap.rs` and a small hook in `transfer.rs`. The flows
and the confirm are reused. The care is in the store-opener plumbing through the waiter and in the claim lifecycle across a
12-minute async swap. The tests need a rig that combines #193's live flows with #199's live drive.

## Open questions (orchestrator; defaults above so work can proceed)
- Q1: a live swap needs both drive and LiveAgents, and drive without LiveAgents refuses with `NO_SWAP`. (Default: yes.)
- Q2: a swap to a bare-shell lane waits, noted, like a send, rather than being refused or transferring a lane with no running
  agent. (Default: wait.)
- Q3: vet the target and the Codex before asking the human, so a swap that can't run is refused without a dialog. The
  transfer re-vets anyway. (Default: yes.)
- Q4: re-check the `status.db` writer gate at OK and refuse if a Keitora app started, but not during the run phase.
  (Default: yes, at OK only.)
- Q5: a swap *from* Antigravity keeps the desktop app's `swap_refusal` text, including its "use reset --to … instead" advice,
  even though live refuses `reset`. (Default: keep, for parity; a live-only rewording can follow with #225.)
- Q6: the confirm dialog stays the same on live and sandbox, with no "real project" line. (Default: unchanged.)
- Q7: `Claims::sweep` also refuses this preview's own leftover `pending_confirm` ids. (Default: yes.)

## Refinement log
- R1 (orchestrator, 2026-12-01):
  - Q1–Q4, Q6 and Q7 are approved as their defaults.
  - Q5 changes: a swap *from* Antigravity on a **live** lane does not use `swap_refusal`'s text, whose "use reset --to …
    instead" would mislead while live refuses `reset`. It gets an accurate live-only refusal: the swap can't run from
    Antigravity on a live lane, and the user should switch the lane's agent in the app (the worktree menu offers "Switch to
    Claude/Codex" on a live Antigravity lane, and the live switch from Antigravity runs, so the remedy is real). A test pins
    the live text and that it never mentions `reset`. The sandbox keeps the desktop app's text unchanged. The reset advice
    returns on live only when live `reset`/`wake` lands as its own parity task.
