# 004 — backend seam: trait block, mock state, script driver

**Sequential.** After 002 and 003 (the wire types); before 005, 008. Rules: `000-prompt.md`.

## Goal

Everything the banners and the perf overlay call, on the `Backend` trait and scripted in `MockBackend`:
the updater state machine, agent updates, resume-now, the leased perf sampler on a script driver, hooks,
actions and ignored events in the rail store. No UI.

## Prerequisites

- 002 and 003 committed. Read `gpui/backend/src/backend.rs` (`subscribe`, `UiStub`) and `mock.rs`
  (`act`, `ticker`, `Timer`, the recovery tick) before starting.

## Implementation

Proposal sections "App update banner" (Backend, Mock updater), "Agent update banner" (Backend, Mock),
"Recovery banner" (Backend, Mock), "Perf overlay" (Backend, Mock script driver, Mock sampler), "Tests"
(Backend).
1. `backend.rs`: **one "Banners and overlays" block at the end of the trait**, after `subscribe`:
   `update_status/check/download/apply`, `agent_updates_status/check/agent_update_skip/
   agent_update_restart`, `recovery_resume_now`, `perf_subscribe/unsubscribe/snapshot`. New events
   `UpdateStatus`, `UpdateProgress`, `AgentUpdatesStatus`, `AgentUpdateRun`, `PerfSnapshot`. New
   `UiStub::{AgentUpdate(CliKind), QuitForUpdate}`. **Keep** `UiStub::TogglePerf`/`OpenShortcuts` until 008
   and 009 replace their callers.
2. `mock.rs`: the updater table (constants `MOCK_CURRENT_VERSION`, `DOWNLOAD_TOTAL`, `DOWNLOAD_STEP`,
   `DOWNLOAD_STEPS`; the download steps run in its own future on the mock's `Timer`); agent-update state
   and restart keys (stopped, then live, across projects); resume-now; `set_recovery`; the script driver
   (`SCRIPT_STEP`, `scripts(timer)`, `step_scripts`, `scripts_active`, the unbounded wake channel,
   `script_steps`); the sampler with its constants, xorshift32 rows seeded `0x9E37_79B9`, history of 150;
   `perf_sample_now`; hooks `set_update_available`, `set_update_status`, `set_update_phase`,
   `set_agent_update`, `finish_agent_run`; new `Action`/`ActionKind` variants so `fail_next` and `delay`
   cover them (`injected failure: UpdateDownload` and so on).
3. `store.rs` `route_event`: one arm returning `(vec![], vec![])` for the five new events (the match is
   exhaustive). No `main.rs` change yet (the driver is spawned in 008).

## Validation

After the tasklist check:
```powershell
cargo test -j 4 -p keitora-ui-backend -p keitora-ui-model
cargo check -j 4 -p keitora-gpui
cargo clippy -j 4 -p keitora-ui-backend --all-targets -- -D warnings
cargo clippy -j 4 -p keitora-gpui --all-targets -- -D warnings
```
Tests (same commit, over `&dyn Backend` plus hooks, the names from the proposal's "Backend (mock)" list):
the eight updater tests, the three agent-update tests, the two recovery tests, the eight perf tests.
`the_recovering_scenario_loads` comes with 007. The existing mock, scenario and rail suites stay green.

## Commit

```
feat(backend): add the updater, agent update, resume and perf sampling seam with scripted mock behaviour

Co-Authored-By: Claude Opus 5.5 <noreply@anthropic.com>
```
