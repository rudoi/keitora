# 008 - Per-pane recovery UI

## Goal

Give each pane React's recovering and suspended overlays: state and copy from the recovery snapshot, the "Resume" and "Start fresh conversation" buttons, click-to-resume, resume-on-focus, and a Start fresh confirm, over `recovery_focus` and `recovery_start_fresh`.

## Design docs

`05-app-and-pane-ui.md` sections 3 and 4 (and the matching Tests); `proposal.md` section 9; `02` for the Backend calls (done in stages 3 and 6).

## Prerequisites

Stages 3 (mock `recovery_focus`/`recovery_start_fresh`, `set_recovery`), 6 (real calls), 7 (notice line shares `overlay.rs` and `pane.rs`; do it after to avoid conflicts). Series 1 complete.

## Implementation

Paths: `app/` = `gpui/app/src/`, `model/` = `gpui/model/src/`.

1. **Model, failing tests first** (`model/recovery.rs`, beside `banner_visible`): every phase x {no item, queued, resuming, suspended, settled}. Implement `PaneRecoveryState { Recovering, Suspended }`, `recovery_item(info, project, worktree)`, `pane_recovery_state(info, project, worktree)` (rules in order: the key's item `Suspended` -> `Suspended`; in `settled` and phase not `Paused` -> `None`; any non-`Healthy` phase -> `Recovering`; else `None`),
   and `recovery_pane_message(info, item) -> &'static str` (table in `05` section 3; copy the strings byte for byte from `src/lib/recovery.ts:43-58`, with U+2026, U+2014, U+201C and U+201D).
2. **Overlay spec, failing tests first** (`app/focus/overlay.rs` tests): `overlay_spec(status, spinner_due, failure, recovery_message, has_item)`: `Recovering` shows the spinner, the message, and `[RecoveryStartFresh]` only when `has_item`; `Suspended` shows the existing text and `[RecoveryResume, RecoveryStartFresh]`. New `OverlayButton::RecoveryResume` (label "Resume", primary, id `recovery-resume`) and `RecoveryStartFresh` (label "Start fresh conversation",
   secondary, id `recovery-start-fresh`); the existing `StartFresh` stays.
3. **Pane feed, failing component tests first** (`app/focus/tests/recovery_panes.rs`, registered in `app/focus/tests.rs`, GPUI `TestAppContext` over the mock): `crash_server(false)` plus ticks: the shown pane goes Recovering with the phase's message, then Running at `Healthy`; `crash_server(true)` with a queued key shows "Waiting for its turn to resume..." and the Start fresh button; a key forced `Suspended` with
   `MockBackend::set_recovery` shows the Suspended overlay with Resume and Start fresh; a click on the overlay, the Resume button, and the pane becoming shown each call `recovery_focus` (the mock records the action; once per focus for resume-on-focus). Implement: `TerminalPane::set_recovery(state, message, has_item, cx)`; `react` (`pane.rs:802-808`) passes the mapped `PaneRecovery` to `next_pane_status` instead of `Idle`;
   `press` emits `PaneRequest::RecoveryFocus` / `RecoveryStartFresh` (two new variants); a pointer press on a `Suspended` overlay emits `RecoveryFocus`; `FocusView` reads the rail store's `recovery()` and pushes state, message and `has_item` where `set_daemon` is called (`focus/mod.rs:1286-1288`) and again on store change; `FocusView` handles the requests (`focus/mod.rs:1465-1502`):
   `RecoveryFocus` -> `backend.recovery_focus(..)` with `toast::failure` on error; `RecoveryStartFresh` -> `Rail::recovery_start_fresh(project, worktree, cx)`.
4. **Start fresh confirm, failing tests first** (`app/rail.rs` tests, near the `kill_session` tests): `Rail::recovery_start_fresh` **always asks** with `kill_confirm(SessionKill::Fresh)` (it does not consult `kill_needs_confirm`, because a recovering session reads offline); confirming calls `backend.recovery_start_fresh(resolved, worktree)`; declining calls nothing; a `false` answer falls back to
   `session_restart(resolved, worktree, true)`; errors toast as today.
5. `gpui/terminal/src/pane_status.rs` should need no change (the reducer exists); if it does, add a test there first.

## Validation

Run the environment preamble from `000-prompt.md`, then:

```bash
cargo test -j 4 -p keitora-ui-model
cargo test -j 4 -p keitora-terminal
cargo test -j 4 -p keitora-gpui
cargo test -j 4 -p keitora-ui-backend
cargo clippy -j 4 --workspace --all-targets -- -D warnings
pwsh scripts/cross-check.ps1 -Target linux -Clippy
```

## Commit message

```
feat(gpui): show recovering and suspended panes with resume and start-fresh

Derive each pane's recovery state and copy from the recovery snapshot, feed
it to the pane's status, and render React's recovering and suspended
overlays with Resume and Start fresh buttons. A click on a suspended pane,
the Resume button and focusing a suspended pane resume it; Start fresh
always asks first and falls back to a fresh restart when recovery holds no
entry for the session.

Co-Authored-By: Claude Opus 5.5 <noreply@anthropic.com>
```

## Risks / notes

- `app/focus/mod.rs` is a shared merge surface with live-launch work; keep the recovery feed in small, separate functions.
- Start fresh on a Recovering pane appears only when the key has a queue item (React `TerminalPane.tsx:2150`).
- The contract does not stage a Suspended key on a backend (a parked gate is not reachable there); Suspended is covered by model, mock and app tests only.
- The overlay's text and punctuation must match React; verify with a string-equality test per row of the table.
