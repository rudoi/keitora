# 004: view checks

## Goal
`hooks_vs_herdr` and `herdr_unknown` fire from the engine's views and per-key facts against the project's hook rows, under
the same staleness #224 publishes. Needs #223 and #224.

## Implementation (proposal: scope 4, design "Key health", "Views as the checks read them", "Hook evidence", A1, A4)
- **`TurnEngine::key_health() -> Vec<(SessionKey, KeyHealth)>`.** From `Inner.memory`: `present_since_ms`,
  `unknown_since_ms`, `view.pane_id`, sorted. It is the mapping of `src-tauri/src/engine/mod.rs:909-927`. Skip it if ren
  added it (A1).
- **Views.** For each hosted key in `views()`: `View::to_status(&key)` with `stale` from #224's rule (A4: call #224's
  helper; the fallback is `view.stale || engine.unjudged(&key)`). A key with no view gets `None`.
- **Hook evidence.** `hook_rows_and_driven` (`be/health.rs:435-454`) becomes one `read_rows(&rs.store)` per project through
  `state.stores.with`:
  - `rows[wt]` → `WorktreeInputs.hook`;
  - all rows → `ProjectInputs.hook_rows` (worktree, `written_ms`);
  - `drive.driven` → `driven`.

  This runs on every home, and `unconfigured_sessions` must read the same rows as before.
- **Presence clear.** With `view` and `key` filled, `agent_start_refused`'s presence clear from stage 002 works too.
- **Pane hint.** `turn_start_not_observed`'s hint now shows (`key.pane_id`).

## Tests
- An agent present 31 s with no hook row, an `offline` row, a row written more than `HOOK_WRITE_SLACK_MS` before
  presence, or a row from another `agent_session` each raise `hooks_vs_herdr` with core's wording. A fresh write clears it
  after two evaluations.
- `unknown` for more than 30 s raises `herdr_unknown`. A status change clears it at once.
- A stale view (no lane, an unjudged delivery) or a non-Up link silences both.
- The monitor's per-key staleness equals the rows #224 published in the same tick (one fixture, both read).
- `agent_start_refused` clears once the agent is present since the launch.
- `turn_start_not_observed` names the pane in its hint.
- Sandbox: `read_rows` keeps `unconfigured_sessions` and `driven` as before (#178's tests stay green).
