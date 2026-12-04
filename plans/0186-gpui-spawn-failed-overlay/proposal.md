# 0186 — GPUI: the spawn-failed overlay at React parity

## Goal

When a session's launch fails, the pane says what failed and offers the right next step, as
React's TerminalPane does (`src/components/TerminalPane.tsx:2003-2017`,
`src/lib/transferPhase.ts:351-378`):
- **It names the CLI:** "Failed to launch claude — is it on PATH?"
- **It shows the backend's own failure line** when it already names the CLI ("claude did not
  start: … (tried: …)") as the message. Any other error goes on the detail line.
- **"{CLI} wants to update before it starts"**, when the launch stopped on the CLI's update
  screen (`AgentUpdatePrompt: <cli>`), with **Update {CLI}** (opens the agent-update dialog)
  beside **Retry**.
- **Kill & Restart and Start fresh repeat a failed transfer launch's flavour**
  (`restartAfterFailure`), so a worktree that came over fresh is never resumed instead.

Today `gpui/app/src/focus/overlay.rs:113-116` says "Failed to start the scratch pane" for any
failure, with the attach error as detail.

## How a failure reaches the pane today

GPUI launches go through backend calls, never from the pane:
- the rail's Launch and Restart (`rail.rs` `lane_action` → `call`);
- the pane's overlay buttons (`PaneRequest` → the rail);
- the transfer store's restart (`pane_overlay_store.rs` `TransferEffect::Restart`).

A failed call only toasts. The pane waits on its session source, which settles with "no
session started in {wt}" → `SpawnFailed`. The backend's error never reaches it.

## Design

### Model (`gpui/model/src/launch_failure.rs`, ports of the React helpers)

- `update_prompt_cli_of(error) -> Option<CliKind>`: `AgentUpdatePrompt` with an optional
  `:` and a CLI name.
- `spawn_failed_copy(cli, error) -> (message, detail)`: React's rules, word for word.
- `LaunchFailure { cli, error, transfer, fresh }`, and
  `restart_after_failure(Option<&LaunchFailure>, Choice) -> fresh`. The GPUI backend has no
  separate transfer launch: a transfer's restart is `session_restart(fresh)`, the flavour is
  `fresh`, and repeating it is what keeps a fresh transfer fresh. The `transfer` flag is kept
  in the record for that rule.

### Recording a failure (the pane overlay store)

The pane overlay store (already per-session, read by the focus view for the pane overlays)
keeps the last failed launch of each session: `launch_failed(key, LaunchFailure)`.

**Who records:**
- **The rail's Launch / Restart / Kill calls**, on `Err`. The CLI is the worktree's
  (`LaneModel.cli`), `transfer` is false, and `fresh` is as asked. The toast stays; the pane
  gets the full screen.
- **The transfer store's restart**, on `SpawnResult::Err`. The CLI is the transfer's target,
  `transfer` is true, and `fresh` is the effect's.

**It clears** on any successful launch or restart of that session, and when a newer session
binds.

**The error text** is `BackendError::message()` (no kind prefix).

### The pane

- The focus view hands each shown pane its lane's CLI and its recorded launch failure
  (`Pane::set_launch(cli, failure)`) whenever it syncs the pane overlays.
- A recorded failure turns a pane that is attaching or terminated into `SpawnFailed`, as
  React's spawn error does.
- `overlay_spec(status, spinner_due, failure, launch)` builds the screen:
  - With a CLI (a session-backed pane), `SpawnFailed` uses `spawn_failed_copy` over the
    recorded error, or else the pane's own attach error.
  - A scratch pane (no CLI: the mock and isolated terminals) keeps "Failed to start the
    scratch pane".
  - The update variant's buttons are **Update {CLI}** (primary) and **Retry** (Kill &
    Restart's action, secondary). Otherwise they are Kill & Restart and Start fresh.
- `OverlaySpec.buttons` becomes a small `Vec` (the Update button carries its CLI).
- **Kill & Restart and Start fresh** ask the rail to restart with
  `restart_after_failure(recorded, choice)`.
- **Update {CLI}** emits `PaneRequest::UpdateAgent(cli)`. The focus view opens the
  agent-update dialog (`FocusShell::open_agent_update`).

### What doesn't change

- The real GPUI backend doesn't produce "did not start" or "AgentUpdatePrompt" errors yet; it
  emits the update prompt as an event after a launch. The copy rules handle those strings
  when a backend sends them (the mock can), and every other error as a detail. The
  backend-side strict launch is not in scope.
- Toasts for failed rail calls stay.

## Tests (red first)

- **Model:** `update_prompt_cli_of` (with and without `:`, unknown CLI);
  `spawn_failed_copy`'s three branches; `restart_after_failure` (no failure, plain failure,
  transfer failure fresh and not fresh).
- **Overlay:** the session copy, the scratch copy, and the update variant's buttons and
  labels.
- **The store:** record on a failed rail launch and on a failed transfer restart (the
  target CLI, fresh); clear on success.
- **Focus pane tests (mock):**
  - a `refuse_next(SessionRestart, "codex did not start: …")` shows that line;
  - `AgentUpdatePrompt: codex` shows the update variant, and its button opens the update
    dialog;
  - Kill & Restart after a failed fresh transfer restarts fresh.
- **A screenshot demo,** `overlay:spawn-failed-update`, for the update variant.

## Out of scope

- A strict transfer launch on the real backend, and its "did not start" text.
- #173: the running pane's update hint button and restart-after-update (next task, on top
  of this).

## Refine (adversarial review)

Changed by the review:
- **A record never re-fails a retry.** It clears as a launch or restart starts (rail, a
  transfer's restart, restart-after-update) and when the session runs, not only on success.
- **The record supplies copy and buttons only.** The pane's own failed open decides
  `SpawnFailed`, because a failed restart can re-attach to the session that still runs. A
  record promotes only a session-backed pane that is terminated with nothing attached.
- **The CLI copy shows only with a record** on a session-backed pane. A lane that never
  launched keeps its own attach error ("no session runs … launch it").
- **Every held pane gets its record** on each store change, not only the composed overlays.
  The rail keys records by `transfer_key(resolved, worktree)`, and only Launch, Restart and
  Start fresh record (never Terminate). Restart-after-update records too.
- **New buttons:** `UpdateAgent(CliKind)` and `RetryLaunch` (label "Retry", secondary, Kill &
  Restart's action), so `Retry` keeps meaning the daemon's "Retry connection". `buttons` stays
  `&'static` through one row per CLI.
- **The real backend ignores `fresh` today.** The repeated flavour shows on the mock; it is
  right for the backend that honours it.

Skipped:
- **The screenshot demo.** The pane's own overlay isn't a `--demo overlay:` surface, and the
  demo rig has no session-backed source. The focus tests cover the screen.

## Quality pass (`/code-review high` and `/simplify`)

Fixed:
- **A terminated lane's failed launch keeps the pane terminated** (code review, important:
  four findings with one cause). The pane is never moved to `SpawnFailed` by the record any
  more, because the restart buttons it brought are refused on a terminated session, a cleared
  record left a stale screen, and an un-terminate skipped its relaunch. Its screen names the
  CLI and says why over its Launch buttons, and Retry (the update row's) launches.
- **Terminate clears the session's failed launch**, so an old one never reappears on a pane
  reopened later (code review, important).
- **The shell hands panes their failed launches only when those changed** (a generation the
  store bumps), or a pane was added. Every other store notify reads nothing, keeping the
  store's read-the-shown-pane-only rule (simplify).
- **Tidy-ups (simplify):**
  - `LaunchFailure::new` replaces a free helper.
  - The pane filters to session-backed once, in `set_launch`.
  - The transfer path builds the error once.
  - `Store::lane(key, name)` serves the rail's lookup.
  - The test with a conditional second half asserts its status.

Skipped:
- **A newer attach error over the record** (code review, nit). The record clears at every
  launch start and when the session runs, so it is at most as old as the last launch.
- **A fallback CLI when the rail can't find the lane** (nit). It toasts, and the pane keeps its
  own error.
- **One `overlay_spec` with the extra parameter** (the old one is now test-only), **CLI-less
  update rows**, and moving `launch_call` onto `call`.
