# 006: fill the lane's project hooks before each live launch

## Goal
A live agent never starts without Keitora's hooks. Today GPUI's hook writer (`be/hooks.rs`) fills only the project currently
shown, every 30 s. Boot resume and recovery launch lanes in every project, so a lane in a project not shown could start
hookless.

## Decision (orchestrator, R2 in the proposal)
- Before each live launch, write the lane's **own project's** hook files, and only that project's.
- Only with `live_agents` on.
- Go through the existing `HookPolicy::RealProjects(HookGrant)` path and the writer's own fill rules: gap-fill, never rewrite a
  live entry. Add no new kind of write, and no new `HookGrant::mint()` site unless the existing signoff test
  (`hooks.rs` ~:840, which scans for mint sites) is updated to allow exactly that one site with a reason.
- If the hook write fails, refuse the launch with a clear reason (`BackendError::Unavailable("<cli> did not start: Keitora's
  hooks could not be written for <project>: <why>")` or similar, in the stage 003 wording family). Nothing is started.

## Implementation
- Find the writer's per-project fill entry point (the one the 30 s pass calls) and reuse it.
- Call it in the live branch of the launch path. That is `agent_for` after the launcher's `exe_for`, or the start of
  `launch_steps` for live lanes; choose the spot where every live launch (Restart, Fresh, boot resume, recovery, fallbacks)
  passes exactly once per launch.
- The writer must be reachable from the session worker without blocking the UI thread. It already runs off-thread; check.
- Sandbox lanes are unchanged.

## Validation
- With `live_agents` on, a live launch in a project that is not shown writes that project's hook files (temp live-shaped
  home) before the run line.
- An existing live hook entry is not rewritten (gap-fill).
- A forced write failure refuses the launch with the reason; no pane run happens.
- With the switch off, nothing is written.
- Another project's files are untouched.
- The backend-real tests, clippy and fmt pass.

## Commit
`feat(gpui): write a live lane's project hooks before launching its agent`
