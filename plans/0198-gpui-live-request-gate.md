# #0198 GPUI live home: take a CLI request only for a lane running an agent

## Bug

On real projects with the tasks permission, the CLI dispatch-request serve took any fresh
request for a worktree the preview had a live binding for (`runs_lane`). Real-projects mode
opens a shell in every worktree, so that was every request: the preview claimed rows meant for
the user's Keitora, answered its queued sends with "no agent runs in its shell", and treated
bare shells as its own lanes.

## Fix

- `State::runs_agent_lane` (replacing `runs_lane`): a live binding **and** the pane's
  foreground process is the worktree's registry CLI (`State::pane_runs_agent`, the same
  image-name check the dispatch gate and `pane_io` use).
- `takes_live_request(agent, created_at, now)`: a pending row is taken only for such a lane,
  filed under 10 minutes ago. Every other row is left exactly as filed: no claim (the
  compare-and-set `begin` is never called), no answer, no reservation, no audit row. The
  read-only pre-check uses the same rule, so a store with nothing to take is never opened
  writable.
- Board dispatch already reserved and queued on a bare shell (`Gate::NoAgent`); its reason now
  says so (`queue_reason`: "no agent runs in <wt> — reserved") instead of "<wt> busy", which
  read as a running agent.
- The sandbox path is unchanged.

## Tests

- Unit: `takes_live_request` (agent lane fresh / bare shell / too old / future / unreadable),
  `queue_reason`.
- Fake host (`tasks_tests.rs`): one agent lane and two bare shells (one in the same project,
  one in another): the agent lane's request is applied; the bare shells' rows compare equal to
  their filed state, their tasks stay unassigned, and no dispatch-log rows appear; only the
  agent's pane is typed into. Checked to fail with the old `runs_lane`.
- Gated (`live_dispatch_gated.rs`, `KEITORA_TEST_HERDR_BIN`, pin 8486028781c6): the same on a
  real live shell server, with our own `keitora-sandbox-fake` started as `claude.exe` in one
  shell; nothing typed into the bare shells.
