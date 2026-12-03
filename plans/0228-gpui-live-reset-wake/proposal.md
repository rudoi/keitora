# 0228 — GPUI: live drive reset and wake on real projects

## Problem

On real projects the preview refuses `keitora drive reset` and `wake`. `judge` maps
`Parsed::Restart` to `NO_RELAUNCH`, and `serve_live_project` refuses `Pre::Relaunch` as a
backstop. The desktop app serves both:
- **reset** restarts the agent, fresh by default;
- **wake** starts it only when none runs (resuming unless `--fresh`), and answers
  `already_awake` otherwise;
- **`--to`** switches the CLI first.

The sandbox serves both since #174 (`drive_serve::{start_relaunch, run_job, relaunch}`). This
task brings that to live lanes, through #184's live launcher, behind:
- the `status.db` writer gate (#195's own-lease rule);
- both permissions: live drive and live agents (#226 Q1).

It's stacked on #226 (live swap), which lands first. Reset and wake are arms of its
`LiveClaim`, not a parallel path.

## Design

1. **The judge** (`drive_live::judge`):
   - `Restart` with `facts.flows` (present only beside the live-agents signoff) is `Take`.
   - Without it, it's refused with a text naming the agents switch, as `NO_SWAP` does.
   - A waking `send` with no agent is still refused (`NO_RELAUNCH`): only `wake` starts one.
2. **The claim** (`drive::serve_live_project`):
   - `LiveClaim::Relaunch` hands the claimed row to `start_relaunch` (the lane slot, then a
     `DriveJob` on the session worker). The worker owns the row and the claim, as `Swap`'s
     waiter does.
   - The drive permission, the app check and the claim itself are already applied before the
     arm (`live_drive_open`, `begin`, `claims.add`).
3. **The job** (`drive_serve::run_job`/`relaunch`) on live:
   - **Its store:** the job carries the live store (#226's `SwapStore`, made `pub(crate)`), not
     the sandbox's. Its claim is removed when the job ends, unless the relaunch is still in
     flight.
   - **The app check, again:** it re-checks `live_drive_open()` at start (#226 Q4). With an app
     running since the claim, it refuses: "your Keitora app is running: reset or wake there".
   - **Agents only, never a silent shell:** it checks the agents permission (`live_agents`)
     itself, and launches with `restart = true`, because `sessions.launch` on a live lane
     without it would open a plain shell and look like success.
   - **No sandbox registry writes:**
     - a fresh reset doesn't clear the registry's conversation id (`fresh` is honoured by the
       resume decision);
     - `--to` is written narrowly (`persist_worktree_cli_narrow_at`, as the live switch does),
       vetted with the launcher's `exe_for`, refused for Antigravity (`refuse_live_antigravity`),
       and rolled back on failure, as in the desktop app.
   - **Results as the desktop app records them:**
     - `applied` with `{"provider"}`, plus `"already_awake": false` for a wake;
     - a wake of a running agent gives `{"provider", "already_awake": true}`, or a refusal when
       `--to` differs;
     - `awaiting_turn` is restored after a restart (`drive_restore_awaiting_turn`).
   - **The live gate:** a pane is created through the `AfterCutover` gate under Main. A gate
     refusal fails the job with its reason, and the claim is forgotten.
4. **Wording:** `start_relaunch`'s "the sandbox's sessions aren't running" names the lane on
   live.

## Not changed

- **#226's swap**, apart from the `pub(crate)`.
- **The swap-from-Antigravity "reset --to" advice** goes back in after this lands (the
  orchestrator's follow-up).
- **The recovery gate (`admit_user`)** isn't run for a drive job, sandbox or live, as today.

## Tests (first)

Live flow tests on #226's rig (`drive_live(on)`, `Live::agent`, `claims`, `app_holds`, the
lane launcher fake):
- **reset:** a fresh run line, `applied {provider}`, `awaiting_turn` restored, and the claim
  forgotten;
- **wake:**
  - of a bare shell: a resume run, `already_awake: false`;
  - of a running agent: `already_awake: true` and no run;
  - with a different `--to`: refused;
- **`--to codex`:** writes the lane's entry only. **`--to agy`:** refused (Antigravity).
- **Refusals:**
  - the launcher refuses → refused, claim forgotten;
  - no live agents → refused at once, no run;
  - no live drive → row untouched;
  - an app holds `status.db` → untouched;
  - an app starts between the claim and the job → refused with the app text;
- **The main build** behaves the same.
- **`judge` unit tests** for `Restart` with and without flows.
- **The #199 test** `a_relaunch_is_refused…` flips to served, or narrows to "without the agents
  permission".

## Validation

The touched crates' tests (backend-real), gated clippy (the workspace and the gpui feature
sets), both cross-checks, and the full suite once at land prep. Rebase onto the landed #226,
not an intermediate tip.

## Refine (adversarial review), these replace the design above where they differ

- **R1. A wake never closes what the pane runs.** The job reads the pane's processes again
  when it runs (the serve-time `facts` may be stale), then:
  - relaunches only when nothing but the shell runs;
  - answers `already_awake` when the lane's CLI runs;
  - otherwise refuses with "@wt is running <image>; retry the wake", matching the desktop
    app's `wakeRetryReason`.
  A reset still restarts, as the desktop app's does.
- **R2. A fresh reset stays fresh.** The target CLI's registry conversation id is cleared
  through the narrow write (`ProviderIds::keep().with(target, Clear)`), as the sandbox does.
  Otherwise the next non-fresh launch (rail Restart, recovery, a later wake) would resume
  the old thread.
- **R3. A gate refusal on the new pane is said plainly.** `launch_steps` closes the old pane
  before the new one passes the gate, as #184's rail Restart does today.
  - The row reads "reset failed: the old pane was closed and the new one was refused
    (<reason>); the lane has no shell now: relaunch it from Keitora".
  - It's tested with `FakeHost.refuse_create`.
  - Changing the shared launch order (create first, then close) is out of scope here.
    Backlogged as #229.
- **R4. The desktop app's texts.**
  - `"{reset|wake} failed: {reason}"`, with `" (provider restored to X)"` or `" (could not
    restore provider X: e)"` appended.
  - A failed switch: `could not switch @wt to X: e`.
  - Errors are shown by message, never `Debug`.
  - `--to agy` is refused before the already-awake check.
  - The `--to` rollback writes back only while the entry is still the target, so it never
    overwrites a drawer change made meanwhile.
- **R5. `NO_RELAUNCH` is reworded.** It stays the refusal for a waking `send` with no agent:
  "no agent runs in @wt: run `keitora wake` first (it needs "Launch agents on live lanes")".
- **R6. The job re-checks** that no transfer runs on the lane (`transfers.is_transferring`).
  After a restart it clears the lane's dispatch holds, as the desktop app's `clear_sent` does.
- **R7. Claims and stores.**
  - The job uses the live store (#226's `SwapStore`) and forgets its claim through #226's
    `Claims::forget_if_settled` once the row reads settled.
  - A wake of a worktree with no preview shell is `Leave`, as now, and noted. It times out with
    no reason, where the desktop app would launch it. Accepted.
- **R8. The sandbox's result** drops `"restarted": true` for the desktop app's keys
  (`provider`, `already_awake`). The CLI reads only those.
- **Tests added:**
  - a wake while a non-agent program runs (refused, nothing closed);
  - a fresh reset, then a rail Restart, runs fresh;
  - a gate refusal on create (the row text);
  - an app starting between the claim and the job, with the worker held by a rail launch whose
    create blocks.

## Quality pass (`/code-review high` and `/simplify`)

Fixed:
- **A wake reads the pane once and fails closed** (code review, three important findings).
  `State::pane_foreground` answers `Bare`, `Agent`, `Other(image)` or `Unknown`, from one
  process read.
  - A process-query error, a missing shell pid, or a program with no image is `Unknown`, and
    the wake is refused with a retry.
  - A shim-launched lane counts its agent only when the CLI or a script host (node, bun, deno,
    python) runs.
  - So a build the server can't name is never killed, and a shell reported without its pid
    isn't mistaken for a program.
- **A live launch never opens a plain shell** (altitude). `Sessions::launch_agent` refuses where
  `launch` would quietly open a shell without the agents permission. The relaunch keeps the
  sandbox's `restart` rule, so `restart` means only "close the old pane first".
- **The live re-checks are one function, `live_preflight`** (simplify): the drive permission
  and the app each get their own text, then agents, the transfer hold (`held_text`, shared)
  and Antigravity.
- **The narrow write goes through the transfer seam** (`live_quiet_home(..).persist`), as the
  live switch's does. The new registry accessor is gone, and the config is resolved once
  (reuse, efficiency).
- **"The old pane was closed"** is said only when the lane really has no session left
  (code review).
- **The sandbox's tests read the desktop app's result keys** (`provider`), now that
  `restarted` is gone (code review, important).
- **`NO_RELAUNCH` is renamed `NO_AGENT_TO_WAKE`**, two doc comments are back on their
  functions, and a `match` on a bool is an `if` (simplify).
- **New tests:**
  - a live `--to codex` reset changes only the lane's entry;
  - an unreadable pane starts nothing;
  - a terminated lane's wake is left alone, as R7 accepts for any lane with no preview shell.

Noted, not changed:
- **`DriveJob.claims` still marks a live job** (altitude, simplify). A shared "place" type
  carrying the store, the persist and the preflight would also mean moving #226's
  `SwapStore`. That's a follow-up refactor across both flows.
- **The judge gates on the live flows, the job on the agents permission.** Both come from the
  same signoff (`LiveFlows` exists only beside it), so the texts agree.
- **A store that can't be opened when the job ends leaves the row claimed** until the next
  start's sweep refuses it as a leftover. That's logged, as the sandbox does.
- **Tests not written:**
  - an app starting between the claim and the job (the worker can't be paused at that point
    in the rig);
  - the dispatch-hold clear (no live dispatch in this rig).
  Both are covered by reading the code.

## Rebase onto 8027b4f5 (the lifted Antigravity refusal)

Live lanes now switch to Antigravity (#225 removed `refuse_live_antigravity`), so a live
`reset --to agy` is no longer refused before it runs. It goes through the launcher like any
other target. The preflight drops that check, and its test drops the case.
