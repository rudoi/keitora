# 0130 — The intermittent workspace test failure

Branch `llm/andrew/keitora/0130-flaky-workspace-test`, off gpui-poc `252ee0ef`. Task #130,
found during the background-notifications validation (#124).

## Symptom

One `cargo test --workspace` run in several fails. Every test that reports passes; the
`keitora-ui-backend-real` lib test binary instead dies mid-run:

```
error: test failed, to rerun pass `-p keitora-ui-backend-real --lib`
process didn't exit successfully: ...keitora_ui_backend_real-....exe (exit code: 0xc0000409, STATUS_STACK_BUFFER_OVERRUN)
```

`0xc0000409` is a Windows fast-fail: Rust's `std::process::abort`. No test name is
printed, because the harness captures output and the process is gone.

## Reproduction

- A loop of whole-workspace runs (scratch `KEITORA_CONFIG_HOME`/`KEITORA_HOME` exported, as
  the validation runs do) failed on run 5 of 15.
- The lib binary alone, run with `--nocapture`, failed on run 6 of 25 and printed the cause:

  ```
  keitora live-path guard: KEITORA_HOME=<scratch>/home was inherited from the environment
  that started the tests, so it names a running home ...
    keitora_tasks::live_guard::enforce
    keitora_tasks::home::keitora_home
    keitora_tasks::config::expand_tilde
    keitora_tasks::config::normalize_db_path
    keitora_tasks::config::effective_config
    keitora_ui_backend_real::real::State::task_dbs
    keitora_ui_backend_real::poll::Revisions::tick
    keitora_ui_backend_real::poll::Poller::run_once
    (the backend's worker thread)
  ```

- Single-threaded (`--test-threads=1`), ten runs never failed: the window is narrow.
- A throwaway probe (not committed) made it deterministic. It deleted a sandbox repo's
  `keitora.toml` and called `poll_sessions_once`, and the same guard abort followed every
  time.

## Cause

1. **A project with no `keitora.toml` defaults its task DB into Keitora's home.**
   `effective_config` falls back to `ProjectConfig::scaffold`, whose DB path is
   `~/.keitora/{name}/shared/tasks.db`. In a guarded test build that path goes through
   `keitora_home()`. The live-path guard refuses it unless a test-set override is held, and
   the refusal aborts the whole binary on purpose (`live_guard.rs`), so a caught panic
   can't hide it.
2. **The tests delete the sandbox while its backend still polls.**
   - The helpers return `(backend, …, tmp)`. In `let (b, _, tmp) = …`, Rust drops `tmp`
     first (checked with a standalone program), so the `TempDir` is deleted while the
     backend and its session-poll timer are alive.
   - Even where the backend goes first (the contract subject orders its drops),
     `RealBackend`'s drop doesn't stop its threads. The worker drains ticks already queued,
     each holding its own `Arc<State>`.
3. **The race.** A tick reads the registry while it still exists (the sandbox filter
   reaches `effective_config` through `project_problems`, and passes: the config is there). Recursive deletion then removes a
   repo's `keitora.toml`, and the same tick's `task_dbs` resolves that project afresh. It
   falls back to the scaffold, resolves `~/.keitora`, and the guard aborts.

It is not caused by the exported scratch homes. With the override unset, the guard also
refuses (an unset override is refused like an inherited one). The guard is doing its job;
the tests let a backend outlive its sandbox.

## Fix

- **`RealBackend::quiesce` (test builds).**
  - It stops the session poll, joins its timer thread, and waits for the worker to finish
    everything queued. After it, no tick runs.
  - `RealBackend`'s drop calls it in test builds, so a dropped backend never ticks again.
    Production drop is unchanged: no blocking at app exit.
- **`SandboxDir` in the tests.**
  - The helpers (`real_backend`, `concrete`, `tasks_backend`, settings' `sandboxed`) hand
    out a `SandboxDir` in place of the bare `TempDir`. It holds a weak reference to the
    backend over it.
  - On drop it quiets that backend first, then the dir goes. The `(b, …, tmp)` drop order
    is then harmless, and no call site changes.
  - It derefs to `TempDir`, so `tmp.path()`, `sandbox_of(&tmp)` and the like still work.
- **A quiet poller.** `quiesce` first marks the poller quiet, and a quiet `run_once` reads
  nothing. A tick the timer queues late still runs, but reads nothing. That covers a test
  that took the timer's handle, so the join couldn't wait for it
  (`the_session_poll_ends_with_its_backend` does).
- **The settings worker drains too.**
  - `Settings::new` queues a first dependency refresh on its own worker, and nothing awaits
    it. Its registry load runs the sandbox filter, which resolves every project's config.
  - A third stress run caught this one aborting the same way (1 in 40, once the poll
    was fixed).
  - `quiesce` now also waits for the settings worker to finish what's queued.
- **No agent-update schedule in the backend tests.**
  - `real_backend` and `concrete` used `RealBackend::new`, which runs the production
    settings parts with the agent-update schedule on.
  - Its thread isn't joined with the backend, and a check running as the sandbox goes reads
    the registry and the active config. That is the same abort, from another thread.
  - They now use the production parts with `schedule: false` (`unscheduled()`). The tests
    that exercise the schedule build their own parts.
- **Regression tests.**
  - `a_tick_queued_after_quiesce_reads_nothing` takes the timer's handle first, quiesces,
    then writes a hook and polls, and asserts no `SessionsChanged`.
  - The first one follows. `a_sandbox_is_deleted_only_once_its_backend_is_quiet` queues slow
  work on the worker, drops the sandbox dir, and asserts three things in order: the work
  ran, the poll was stopped and joined, and then the dir was gone. It fails with the
  quiesce removed from `SandboxDir`'s drop, and passes with it.

Nothing is weakened. The guard still aborts on any real live-path resolution.

## Not changed (recorded, follow-up)

- **Production sandbox, file-less project.**
  - In a non-guarded build, a sandboxed app whose project loses its `keitora.toml`
    resolves that project's default DB under the user's real `~/.keitora`.
  - The sandbox filter drops such a project within the same load. The exposure is the gap
    inside one call: `task_dbs` (`real.rs`), `diff::target` and `active_config` each resolve
    the config again after filtering.
  - A filter that drops file-less projects up front would not close that gap, because it
    is check-then-use. `diff::spec` also reads the unfiltered registry.
  - The real fix is to resolve once and refuse file-less projects in every sandboxed
    resolution, for example with a strict `effective_config` that never scaffolds.
  - Also, `effective_config` expands the scaffold's `~` path before applying the registry's
    `db_path` override. So a file-less project whose registry entry moves its DB still
    resolves Keitora's home. That is cheap to fix in core.
  - This is a production behaviour change beyond this flake, so it is filed as a follow-up.
- **The canary integration test** (`tests/live_canary.rs`) sets its own temp
  `KEITORA_HOME`, which the guard allows, so it can't abort this way. It doesn't get the
  test-only quiesce, because it builds without `cfg(test)`.

## Validation

- **Stress:** the backend-real lib binary 40 times in parallel mode, with the inherited
  scratch homes that reproduced the abort; then the whole workspace suite repeatedly.
- **The usual full set:** fmt, three clippy runs, workspace tests and the `--bins
  --features` run, `yarn test`, and every commit building.

## Commits

1. `plan(gpui-backend-real): find the intermittent workspace test abort`.
2. `fix(gpui-backend-real): quiet a backend before its test sandbox is deleted`
   (`quiesce` with the quiet poller, the drop hook, `SandboxDir`, the unscheduled settings
   parts, and the regression tests).

## Refine: review outcomes

- **Fact-check:** every causal claim holds. Wording fixed: the filter reaches
  `effective_config` through `project_problems`.
- **Adversarial: sound with changes, all taken.** The changes are the quiet poller (a taken
  timer handle reopened the race), no agent-update schedule in the backend tests (an
  unjoined thread reading config), and this section's corrected production analysis.
- **No deadlock found.** No job, pool closure or callback holds an `Arc<RealBackend>`.

## Results

- **A/B, 10 runs each, alternating, under the same load:** the base binary failed 2 runs
  (one guard abort, one `watch_guards_follow_the_worker_and_outlive_the_backend_harmlessly`
  timeout). The fixed binary failed none.
- **The fixed binary alone:** 0 guard aborts in 49 runs with output uncaptured.
- **The perf-overlay timeouts** (`the_perf_overlay_samples_while_subscribed_and_stops_with_the_backend`,
  5 of 43 in one loop) came only from the slowest runs, with the machine at 99% CPU. There
  were none on either side in the A/B. They are environmental, and the 30 s bound is
  unchanged.
- **`watchers_reach`** waited 2 s for a diff-watch acquire queued on the worker. It now
  waits up to 10 s and returns as soon as the count is reached. The assertion is unchanged.

### src-tauri (asked in the same run)

- **The drive suite** (117 tests) passed 40 of 40 runs on its own.
- **The full src-tauri lib** failed 1 of 20 runs:
  `backend::herdr::tests::restart_stops_starts_reconciles_and_resumes_each_session_in_order`
  asserted "status pushed after Healthy".
  - The recovery driver's `publish` flips the gate view to Healthy. The Healthy event, and
    the status push behind it (`Host::emit`), run as the driver's next command.
  - `wait_recovered` polls only the gate, so the test could read the events before that
    step.
  - The test now also waits (bounded, like `wait_for`) for the Healthy event and a status
    push after it. All its assertions are unchanged.
  - After the change, 30 of 30 full-lib runs passed.
- No production change there: the order in which the driver emits is correct.

### After the quiet window (rebased on gpui-poc `0b40d43d`)

- **Whole-workspace runs:** 10 in all: 6 clean before the window, 4 after (2 of them
  failed, below). The window's killed run is excluded.
- **keitora-tasks lib aborted (`0xc0000409`, the guard):** the same class, in another crate.
  - `config::tests::resolved_worktrees_dedupes_names` and
    `resolved_worktrees_populates_cli` call `Config::resolved_worktrees`, which loads the
    user registry for the default CLI, without holding an `EnvOverride`.
  - They passed only while another test's override happened to be live.
  - They now hold `EnvOverride::isolated()`, as
    `fileless_project_resolves_scattered_worktree_paths_as_available` already does.
  - 3 of 30 runs of the lib binary aborted before the fix, 0 of 30 after.
- **keitora-stream `fault_mix`:** `screen_matches_the_server_after_any_fault_mix` failed
  once in a workspace run ("seed 42: work appeared after the stream settled": one more
  `pump` returned `Changed { more: false }` after the screen matched). It passed 200 of 200
  runs on its own.
  - It is a different cause, in the byte stream that feeds the terminal pane, and not a
    small fix. It is handed to the orchestrator to file separately, not changed here.
