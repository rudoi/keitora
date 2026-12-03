# 0173 — GPUI: the pane's update hint opens the dialog, and restart-after-update restarts

## Goal

Two pieces the cutover audit (`plans/0109-gpui-cutover-audit/audit.md`) lists as stubs:

1. **The pane's update hint.** Its Update button (`PaneOverlaysEvent::UpdateNow`) records
   `UiStub::AgentUpdate` (`gpui/app/src/focus/mod.rs`). It should open the agent-update dialog
   for that CLI, as the banner's Update does (`FocusShell::open_agent_update`).
2. **Restart-after-update** is described as a recorded no-op (`plans/0096-gpui-banners/parity.md`,
   the banner's `restart` doc).

## What the code does today (checked)

Restart-after-update already works end to end; only the docs and the proof are missing:
- The banner's or dialog's Restart calls `agent_update_restart(cli)`.
- The real backend's core `AgentUpdates::restart` emits `agent-updates://restart` with the
  stopped and live sessions. The settings service turns it into `Event::AgentUpdateRestart`.
- The pane overlay store marks each session, and `resolve_restart` restarts the running,
  mounted ones (`restart_now` → `session_restart`). The others get the "restart to use"
  notice.

## Change

- `UpdateNow(cli)` calls `open_agent_update(cli, window, cx)`.
- The banner's `restart` doc and the parity notes say what happens: the sessions restart.
- **Proof, by tests:**
  - **Focus rig (mock):** the hint's Update opens the dialog, replacing the stub assertion.
    The banner's Restart (the real entry point) restarts the shown running session through
    the event and the store (`Action::SessionRestart`).
  - **Real backend, on its sandbox fixture:** `agent_update_restart` sends
    `Event::AgentUpdateRestart` naming the restarted sessions. That is the event the store
    acts on.

## Out of scope

- The update flows on real CLIs on live data (#179's), and the real backend's launch errors
  (#184).

## Quality pass (`/code-review high` and `/simplify`)

The code review found no correctness bugs.

Fixed:
- **`UiStub::AgentUpdate` is gone.** Nothing builds it any more (simplify; code review, nit).
- **The hint test proves the dialog opened** by its own Cancel button and its title, not by a
  label a pane button shares (simplify).
- **The banner test's name drops "honest"**, which described the old no-op toast (code
  review, nit).

Skipped:
- **Moving the restart test beside the update-flow tests** (`daemon_updates.rs`). It drives
  the pane overlay store and sits with that store's other restart tests.
