# #115 research — activity, perf, health, watchdog, recovery

Read-only, on `llm/andrew/keitora/0115-gpui-activity-backend` (HEAD `59430155`). Paths are
relative to the repo root. "Tauri" = `src-tauri`, "core" = `crates/keitora-core`.

## 1. The Tauri modules

### 1a. Activity engine — `src-tauri/src/activity/` (4,463 lines)

| File | Lines | Role |
|---|---|---|
| `mod.rs` | 644 | `WorktreeActivity` (45), `ActivityState` (228), `compute` (323), command `worktree_activity` (417) |
| `workflow.rs` | 873 | `WORKFLOW_STATE.json` reader: `discover` (288, bounded tree walk), `WorkflowSlot` (334), `read_workflow` (364), `now_ms` (454) |
| `branch.rs` | 229 | branch from `.git`/`HEAD` with no subprocess; `BranchCache` |
| `progress/mod.rs` | 1,323 | `UbtEngine` (152), `tick` (220), `impl Default` (186) |
| `progress/ubt.rs` | 529 | `ubt_log_path` (23), log-line parser |
| `progress/tail.rs` | 513 | tail cursor over the shared UBT log |
| `progress/procs.rs` | 352 | `UbtProbe` trait (40), `SysinfoProbe` (45), `FakeProbe` (187, `cfg(test)`) |

- **Entry point:** `ActivityState::compute(&SharedBackend, &SessionEngine)` (mod.rs:323), served
  by the polled command `worktree_activity` (mod.rs:417-424). No event is emitted. React polls
  `invoke("worktree_activity")` (`src/lib/ipc.ts:473`, `src/lib/sessions.ts:277`). The state
  is managed at `host.rs:2370` and registered at `host.rs:2498`.
- **Inputs per tick:**
  - Worktrees: `enumerate_worktrees` (mod.rs:272) calls `UserConfig::load()` (273, the process
    registry), then `effective_config` (278), then `resolved_worktrees()` (286, which loads the
    process registry again; already banned in `gpui/backend-real/clippy.toml`). Only
    `Available` worktrees count. The result is cached for 5 s (41).
  - Branch and workflow: filesystem reads only. Activity writes nothing outside tests.
  - UBT: the shared log at `dirs::data_local_dir()/UnrealBuildTool/Log.txt` (ubt.rs:23-29, a
    live per-user folder) plus a `sysinfo` process scan (procs.rs:150). Both are wired only
    by `impl Default for UbtEngine` (progress/mod.rs:186-191). `UbtEngine::new(log, probe)`
    (196) takes them explicitly.
  - Drives: each project's task DB through core's `ReadStores` (mod.rs:130-133 →
    `keitora_core::projects::stores::shared()`), opened read-only (stores.rs:46).
  - **Working dot:** a build is `Running`, or `working_keys(engine.all_views())` (mod.rs:308,
    360) is `busy` or `waiting`. These are the engine's herdr-reconciled views, not raw hook
    rows.
  - `client.list_sessions()` (363) is called only to keep the backend's live set fresh.
- **Couplings:** `tauri::State` (25, command only); `crate::backend::{SessionKey, SharedBackend}`
  (28); `crate::engine::{SessionEngine, SharedEngine}` (29);
  `backend::herdr::keymap::normalize_either_separator` (27), a one-liner over
  `keitora_tasks::path_key::normalize_path` (keymap.rs:641-643).
- **Resolvers reached:** `UserConfig::load`, `Config::resolved_worktrees` and
  `dirs::data_local_dir`. It reaches none of `keitora_home`, `status_db_path`,
  `user_config_path` (except through `load`), `resolve_active` or `HerdrEnv`.
- **Test helpers outside the module:** only `working_keys_come_from_engine_views` (mod.rs:615-644)
  uses `crate::engine::tests::{ingest_settled, FakeEvidence}` and `SessionEngine::new_for_test`.
  `FakeProbe` has no users outside the module.

### 1b. Perf roots and sampler — `src-tauri/src/perf/` (3,418 lines) plus `backend/herdr/perf_source.rs` (350)

`mod.rs` 456, `attribute.rs` 1,116, `sampler.rs` 973, `roots.rs` 693, `history.rs` 180.

- **Entry points:** the commands `perf_subscribe(AppHandle, State<PerfState>, State<SharedBackend>)`
  (mod.rs:237), `perf_unsubscribe` (275) and `perf_snapshot` (285), registered at
  `host.rs:2499-2501` with state at `host.rs:2372`.
- **Event:** `perf://snapshot` with payload `null` (`SNAPSHOT_EVENT`, mod.rs:56), emitted from
  sampler.rs:473 through `Arc<dyn EmitSink>` (`AppSink(app)`, mod.rs:246). The sampler runs on its
  own thread under a 10 s lease (mod.rs:48, 186-203). It also starts a `perf-roots` thread
  (sampler.rs:~388, `fetch_loop`).
- **herdr seam:** `PerfSource` (mod.rs:145-155) has `panes`, `pane_process_info`, `server_pid`,
  `generation` and `low_headroom`. `NoSource` (157-179) means "no herdr". The real
  implementation is `HerdrPerfSource` (`backend/herdr/perf_source.rs`), reached through
  `backend.perf_source()` (`backend/mod.rs:747`, `herdr/mod.rs:3171`).
- **Inputs:**
  - `sysinfo` across the whole process table (sampler.rs:17, 99), read-only.
  - `std::process::id()` for the Keitora bucket (sampler.rs:399).
  - The worktree roots for path inference, from `ActivityState::worktree_roots`
    (activity/mod.rs:258) through `AppHandle::try_state` (perf/mod.rs:250-255).
- **Couplings:**
  - `tauri::{AppHandle, Manager, State}` (mod.rs:32), commands only.
  - `herdr::cli::PaneProcessInfo` (a 2-field struct, cli.rs:124) and `herdr::ops::HerdrError`,
    which appear in the trait signature. `roots::fetch_step` uses only `e.is_not_found()`
    (roots.rs:283).
  - `herdr::real::cmd_of` (a 5-line `sysinfo` helper, real.rs:680).
  - `backend::{normalize_cpu, SessionKey}` (sampler.rs:20).
  - UBT helpers from `activity::progress::ubt` (attribute.rs:10).
  - `normalize_either_separator` (attribute.rs:13).
  - `log::warn!`.
- **Tests:** `roots.rs` tests use `herdr::fake::FakeHerdr` and `HerdrOps` (roots.rs:309-310) to
  fake `pane_process_info`.
- **Resolvers:** none. Without herdr (`NoSource`) the overlay still shows machine, Keitora, Other
  and path-inferred worktree rows.

### 1c. Health findings — `src-tauri/src/health/` (3,537 lines, 1,742 of them tests)

`mod.rs` 925, `driver.rs` 529, `reconcile.rs` 277, `commands.rs` 64, `tests.rs` 1,185,
`driver_tests.rs` 557.

- **Entry points:**
  - `evaluate(&HealthInputs, now)` (mod.rs:331) is pure.
  - `Reconciler` (reconcile.rs:92) is pure, needing only `keitora_tasks` and `super`.
  - `HealthMonitor::new(HealthDeps)` and `tick` (driver.rs:~176, 207).
  - The command `health_list` (commands.rs:59-64) answers **empty before the monitor starts**.
- **Event:** `health://changed` carrying the full list (`HEALTH_CHANGED`, commands.rs:14), emitted
  from the `notify` closure at `pipeline.rs:529-531`.
- **Construction:** `start_health` (`pipeline.rs:510-542`), called from the pipeline at
  `pipeline.rs:486` and ticked by the `keitora-pipeline` thread (`pipeline.rs:239-260`).
- **Couplings, which are deep:**
  - `HealthInputs` embeds engine types: `HookEvidence`, `TurnHealth`, `LeaseState`, `HerdrLink`,
    `KeyHealth`, `UNKNOWN_FINDING_AFTER`, `turns::CompletionNote` and `STALL_NO_ACTIVITY`
    (mod.rs:23-26, 189, 421, 473).
  - `hooks::{ClaudeSettings, HookFacts}` (27), `watchers::{RestartWhy, WatcherKind}` (28) and
    `deps::floor::parse_version` (865).
  - The driver needs `SharedEngine`, `ViewChange`, `StatusPublisher` (the `FindingSink` impl at
    driver.rs:80 writes `status.db` findings), `status_loop::due` and `PipelineFacts` from the
    drive pipeline.
- **Live resolvers in the real deps:**
  - `real_facts` (driver.rs:401): `UserConfig::load` (404); `hooks::real_facts_paths`
    (hooks.rs:1037: `dirs::home_dir`, `CODEX_HOME`, the agy config dir); `keitora_on_path_cached`.
  - `real_version` (461) runs `keitora --version` from PATH.
  - `real_remedy` (491): `UserConfig::load` (500); `hooks::prepare_new_worktree` writes worktree
    hooks; `antigravity_hooks::sync_registry` makes global writes, gated by
    `global_writes::allowed()` (pipeline.rs:532, `global_writes.rs:20`).

### 1d. Watchdog — `backend/herdr/watchdog.rs` (692)

- It notices a server death in two ways: a child `wait()`, or adopted-server probe failures
  (`ADOPTED_FAIL_THRESHOLD`=3, :31).
- It is built in `death_channel` (`herdr/mod.rs:352-357`), `status_loop.rs:921` and
  `supervisor.rs:846`.
- Couplings: `headroom::{Headroom, HeadroomSnapshot}`, `lifecycle::ServerDeathRecord`
  (watchdog.rs:23-27), and herdr `ops::{Generation, ServerInstance, ExitInfo}` and
  `cli::ServerStatus`.
- It feeds `DeathHandler` (`herdr/mod.rs:360`), which owns keymap, `ResumeStore`, bridges,
  `Supervisor` and `HerdrOps`.

### 1e. Memory-gated recovery

- `backend/herdr/recovery/` (6,643 lines): `machine.rs` 4,561 (pure policy: backoff,
  crash-loop breaker, memory gate via `headroom`, :19); `driver.rs` 1,061; `payload.rs` 374;
  `mod.rs` 647.
- Supporting modules: `headroom.rs` 420 (`Headroom` trait :57, `SystemHeadroom` :64);
  `lifecycle.rs` 461; `watchers.rs` 752 (DB-watcher supervision, which only health reads);
  `supervisor.rs` 1,286 (start and stop).
- **The effectful seam:** `Executor` (recovery/driver.rs:66-86) has `start_server(stop_first)`,
  `reconcile`, `resume_runner`, `notify` and `emit`. Its only real implementation is
  `BackendExecutor` (`herdr/mod.rs:1589-1641`), which calls `supervisor.start` and emits
  `daemon://recovery` (`gate::RECOVERY_EVENT`, gate.rs:21; emitted at mod.rs:1637, 1844).
- **Commands** (host.rs):

  | Command | Line | Calls |
  |---|---|---|
  | `daemon_recovery` | 1870 | `recovery_snapshot()` |
  | `recovery_resume_now` / `focus` / `start_fresh` | 1876-1908 | no-ops without `recovery()` |
  | `daemon_restart` | 1930 | `client.restart()` |
  | `daemon_shutdown` | 1923 | |
  | `daemon_status` | 1856 | |
  | `daemon_stats` | 1915 | |

  Status and stats are pushed as `daemon://status` and `daemon://stats`
  (status_loop.rs:57-59; mod.rs:1883).
- **Without herdr:** the `PtyBackend` default `recovery_snapshot()` is
  `RecoveryPayload::healthy()` (`backend/mod.rs:775-777`). `UnavailableBackend`'s `restart` and
  `shutdown` are `Ok(())` no-ops (`unavailable.rs:164-171`).
- **Resolver of note:** `HerdrEnv::resolve` (`herdr/env.rs:627-636`):
  - It roots at `paths::keitora_home().join("herdr")` and uses `HerdrEnvOptions::from_process()`
    (203-209: `keitora_home`, `env::vars_os`).
  - It then calls `with_options`, which **creates dirs and `fs::write`s
    `<home>/config/herdr/config.toml`** (env.rs:654-674).
  - Its only production caller is `HerdrBackend::new` (`herdr/mod.rs:2004-2007`, from
    `host.rs:2269`). `with_exe_and_home` (642) is used only by the test harness
    (mod.rs:9471, real.rs:882-936).
  - GPUI's own `gpui_terminal::herdr::HerdrEnv::from_process` (`gpui/terminal/src/herdr.rs:234`)
    is a different type that resolves the live env **without writing**. It is used by the
    isolated guards (`isolated/session.rs:231`, `guards.rs:866`).
  - `gpui/backend-real` links neither type (its Cargo.toml has no `src-tauri` and no
    `gpui/terminal`).

## 2. The GPUI side

- **Trait** (`gpui/backend/src/backend.rs`):
  - Reads: `worktree_activity` (202), `daemon_status`, `daemon_stats`, `daemon_recovery`
    (203-205), `health_list` (208), `attention` (220).
  - Actions: `daemon_restart` (288), `stop_all_sessions` (291), `recovery_resume_now` (361),
    `perf_subscribe`, `perf_unsubscribe`, `perf_snapshot` (363-368).
  - Events (85-120): `HealthChanged(Vec)`, `DaemonStatus`, `DaemonStats`, `DaemonRecovery`,
    `PerfSnapshot`. There is **no activity event**.
  - Wire types live in `keitora_ui_model` (`gpui/model/src/types.rs`: `WorkflowState` 230,
    `BuildProgress` 270, `WorktreeActivity` 294, `DaemonRecovery` 493 with `healthy()`,
    `HealthFinding` 556; `perf.rs:11`). Their serde aliases accept Tauri's snake_case.
- **Mock** (`gpui/backend/src/mock.rs`):
  - Activity is fixture data on each project (2479-2486) that `tick()` moves (builds progress,
    `working`).
  - Health, recovery and stats are state; `set_recovery` is at 2342.
  - `daemon_restart` (1037-1082) walks the recovery phases and refuses when not connected and not
    restartable.
  - The perf lease is simulated (1752, 1891-1896, 2967-2981).
  - `attention` comes from fixtures (2541). The latch rules are not ported
    (`model/src/attention.rs:7-9`; in Tauri attention is frontend-derived, `src/lib/attention.ts`).
- **App consumers:**
  - `store.rs` maps reads (`reads!`, 100-117) and events (169-183).
  - `rail.rs:302-306` polls `Read::Activity` every `ACTIVITY_POLL` (2.5 s, mock.rs:73).
  - `banners.rs:89, 117, 167, 292` handle the recovery seed, event and Resume.
  - `perf_lease.rs:65-103` renews the lease; `perf_overlay.rs:97-106` re-reads on
    `PerfSnapshot`.
  - `rail.rs:1104` calls `daemon_restart`; the health glyph (rail.rs:986) is a stub.
- **RealBackend today** (`gpui/backend-real/src/real.rs`):
  - `worktree_activity`, `health_list` and `attention` are empty (518-528).
  - `daemon_status` is `NeverStarted`, `daemon_stats` is `stopped()` (508-514).
  - `daemon_recovery` (536), `daemon_restart` (602), `stop_all_sessions` (606),
    `recovery_resume_now` (694), `perf_subscribe` and `perf_unsubscribe` (698-704) are
    `not_yet` (Unavailable). `perf_snapshot` is empty.
  - The sink maps only the registry and session events (136-163).
  - `gpui/app/src/cli.rs:837` still restricts `--backend real` to `--terminals mock`.
  - The sandbox makes **real git repos and `git worktree add -b <name>` worktrees**
    (`sandbox.rs:9-10, 202-208`), but writes no `WORKFLOW_STATE.json` and no UBT log.
- **Contract** (`gpui/backend/src/contract.rs`): `every_read_resolves` (415-430) accepts Ok or
  Unavailable for all of these. `Subject` has `set_hook` and `tick` (54-68).

## 3. Hermetic on a sandbox with no herdr server, or not

| Signal | Without herdr | Notes |
|---|---|---|
| Branch | **Yes** | `.git`/`HEAD` reads; the sandbox's worktrees are real |
| Workflow stage | **Yes** | needs `WORKFLOW_STATE.json` in the sandbox worktree (Sandbox/World must write it) |
| Drive fields | **Yes** | read-only task-DB reads; empty in a sandbox (no drives) |
| UBT bar | **Yes, if the log path is explicit** | default reads the live `%LOCALAPPDATA%` log; the sandbox should pass `<root>/ubt/Log.txt`; probe `sysinfo` (read-only, machine-wide) or "unavailable" |
| Working dot (build) | Yes | follows the UBT bar |
| Working dot (agent) | **No** | engine views (herdr-reconciled). Tauri with no ready engine reads none busy. Deriving it from stale hook rows would be a departure (0113 Decision A keeps hooks marked stale) |
| Perf overlay | **Yes, with `NoSource`** | machine, Keitora (GPUI pid), path-inferred sandbox-worktree rows, Other; session/herdr rows need `pane process-info` (herdr) |
| Health findings | **Mostly no** | most checks need engine views, link and turns, or the pipeline. `hooks_missing` and `codex_project_untrusted` read live `~/.claude` and `~/.codex`; `version_skew` runs PATH `keitora`; remedies write hooks |
| Watchdog / recovery | **No** | they exist only around a server Keitora starts or adopts; nothing to watch |
| `attention` | n/a | frontend latch rules, not this engine |

## 4. Recommended cut for #115 (ADR 0001: move only what the surface needs)

### 4a. Move to core (one mechanical commit, Tauri re-exports, behaviour identical)

**`keitora_core::activity`:** `workflow`, `branch`, `progress/{mod,ubt,tail,procs}` move as they
are (about 3,800 lines with their tests), plus a new engine split out of `mod.rs`:

- `ActivityEngine { inner, drives: DriveCache, ubt: UbtEngine }`.
  - `ActivityEngine::new(ubt_log: Option<PathBuf>, probe: Arc<dyn UbtProbe>, stores: Arc<ReadStores>)`.
  - **No `Default`.** A derived `Default` would hide the live-log resolver from clippy.
- `compute(&self, worktrees: Vec<WtRef>, busy: &HashSet<String>) -> Vec<WorktreeActivity>`, plus
  `enumerate_worktrees_in(user: &UserConfig) -> Vec<WtRef>`, which uses
  `resolved_worktrees_with(user)`.
- `working_keys` becomes `busy_keys(impl Iterator<(project, worktree, &StatusSession)>)`.
- `composite`, `worktree_roots`.
- `ubt_log_path()` and `SysinfoProbe` stay public but are banned in backend-real.
- `normalize_either_separator` calls `keitora_tasks::path_key::normalize_path` directly; keymap
  keeps its own function.
- The 5 s worktree TTL cache moves with the engine.
- Core gains `sysinfo` (same `0.37`, `default-features = false, features = ["system"]`) and
  `log`.
- Tauri keeps `ActivityState(ActivityEngine)`:
  - Its `Default` passes `ubt_log_path()`, `SysinfoProbe` and `stores::shared()`.
  - It keeps the TTL'd `enumerate_worktrees()` over `UserConfig::load()`.
  - It keeps `working_keys(engine.all_views())`, the `client.list_sessions()` side call, the
    command, and the engine-backed test (mod.rs:615-644).

**`keitora_core::perf`:** `attribute`, `history`, `roots`, `sampler`, and the types, `Lease`,
`PerfShared` and `NoSource` from `mod.rs` (about 3,300 lines).

- **Seam changes**, each with an adapter so Tauri behaves the same:
  - `PaneProcessInfo` moves to core; `herdr::cli` re-exports it.
  - `PerfSource::pane_process_info` returns `Result<_, PaneInfoError { not_found: bool }>`.
    `HerdrPerfSource` maps `HerdrError::is_not_found`, the only distinction `fetch_step` makes.
  - `cmd_of` moves to `core::perf` (6 callers; Tauri re-exports).
  - `SessionKey` and `normalize_cpu` move to `keitora_core::session` (Tauri re-exports; the
    `From<&SessionKey> for UpdateSession` impl at `agent_updates/mod.rs:57` stays legal).
    This is the one type move #113 Decision C deferred, needed now because perf rows key on it.
  - A core `start_sampler(shared, source, sink, worktrees_fn)` holds the thread spawn from
    `perf_subscribe` (mod.rs:238-273). The Tauri commands become thin wrappers.
- The `roots.rs` tests that use `FakeHerdr` either stay in Tauri as `HerdrPerfSource` tests or
  get a core fake `PerfSource`. Prefer the latter, with one Tauri adapter test for the error
  mapping.

### 4b. RealBackend serves

- **`worktree_activity`:**
  - Runs as a worker job: `State::load()` (sandbox-filtered), then `enumerate_worktrees_in`,
    then `compute(wts, &HashSet::new())`.
  - `busy` is empty because there is no server: the same state as Tauri's "engine not ready".
  - Map to `keitora_ui_model::WorktreeActivity` through the existing serde `map`.
  - The engine is built with `ubt_log = Home::ubt_log()`:
    - on a sandbox, `<root>/ubt/Log.txt`;
    - on `--live-home`, `ubt_log_path()` under one `#[allow]`, like `Home::live`.
  - Its probe is `SysinfoProbe` on live and `UnavailableProbe` on a sandbox.
  - It uses its own `ReadStores` instance.
- **`perf_subscribe`, `perf_unsubscribe`, `perf_snapshot`:**
  - The core sampler runs with `NoSource` and `State` as the sink, mapping `perf://snapshot` to
    `Event::PerfSnapshot`. The sampler thread calls the sink directly; that event needs no
    re-read, so this is safe off the worker.
  - `worktrees_fn` reads an `Arc<Mutex<Vec<WorktreeRoot>>>` that each activity job refreshes.
    This keeps registry reads on the worker (0113 quality pass: "ticks run as worker jobs").
  - `Drop for RealBackend` releases the lease.
- **`daemon_recovery`:** `DaemonRecovery::healthy()`, the same as Tauri's
  `recovery_snapshot` default without herdr (`backend/mod.rs:775`). This fixes the banner seed
  failing today.
- **`recovery_resume_now`:** `Ok(())` no-op, matching `resume_now_in` without `recovery()`
  (host.rs:1879-1883).
- **`health_list`:** stays **empty**. This matches Tauri's `health_list` before the monitor
  starts (commands.rs:58-63) and Tauri with no engine. No `HealthChanged` is sent.
- **`attention`:** stays empty; it is out of scope.

### 4c. Stays in Tauri, or Unavailable or refused on GPUI

- **Health monitor:** recommend **deferring the move** to after the engine-to-core refactor task
  (#113 "moved out"), not doing it in #115. `HealthInputs` is built from about 8 engine types and
  `hooks`/`watchers`/`deps`, so moving it now drags the ~4,400-line engine.
- If #115 must move something for health, the honest minimum is:
  - `Severity`, `Remedy`, `Finding`, the check-id constants, `HealthFinding` and `Reconciler`
    (no engine types; about 600 lines);
  - with `evaluate` and the checks staying in Tauri.
  - That gives GPUI nothing to show, so it fails ADR 0001's test.
- **Watchdog, recovery machine/driver, supervisor, headroom, lifecycle, watchers and
  `HerdrEnv`:** stay. They exist only around a server; the server is #103's.
- **`daemon_restart` and `stop_all_sessions`:** **refused**
  (`Unavailable("no private herdr server")`).

### 4d. Recovery safety design (for #103 to fill)

- **A closed target type.** RealBackend holds `server: ServerTarget`:
  - `None` (today) or `Isolated(Arc<dyn IsolatedControl>)`.
  - `IsolatedControl` is constructible **only** from `gpui_terminal::isolated::IsolatedServer`,
    whose `Guards` already checked the home, sockets and live identity
    (guards.rs:45, 380, 430).
  - So no code path can name the live server.
- **Every server action refuses unless the target is isolated.** That covers `daemon_restart`,
  `stop_all_sessions`, `recovery_resume_now` (once real) and any watchdog or recovery start.
  The `Executor::start_server` implementation the GPUI side may later supply must route through
  `IsolatedControl::restart` and nothing else.
- **Tests now** (in backend-real `real_tests.rs`):
  - `server_actions_refuse_without_an_isolated_server`: `daemon_restart` and `stop_all_sessions`
    return `Unavailable`. A recording `ServerTarget` hook asserts no call was made, and no
    `DaemonStatus` or `DaemonRecovery` event fires.
  - `recovery_is_healthy_when_never_started`.
- **Lint:** extend `gpui/backend-real/clippy.toml` (§4e) so even a future dependency on
  `src-tauri` herdr code fails `clippy -D warnings`.

### 4e. Clippy bans to add (`gpui/backend-real/clippy.toml`)

- `keitora_core::activity::progress::ubt::ubt_log_path`: reads the live `%LOCALAPPDATA%`; use
  `Home::ubt_log`.
- `keitora_core::activity::enumerate_worktrees` (if the process form moves too): process
  registry.
- `keitora_core::projects::stores::shared`: the process-wide read handles; use the backend's
  own.
- `HerdrEnv::resolve` (`env.rs:627`), `HerdrEnvOptions::from_process` (203) and
  `HerdrEnv::with_exe_and_home` (642): these **write `config.toml`** under `keitora_home`.
  - They are not reachable today; the ban guards a future move to core.
  - Clippy silently ignores a path whose crate is not a dependency, so record the ban in the
    proposal and add it when the type moves. Check the output for "does not refer to"
    (clippy.toml:4-5).
- `gpui_terminal::herdr::HerdrEnv::from_process` and `gpui_terminal::herdr::keitora_home`: only
  if backend-real ever depends on `gpui/terminal`. They resolve the live herdr env.
- The perf sampler and `SysinfoProbe` are read-only and need no ban. `std::process::id` is fine.

### 4f. Contract cases (`contract.rs`, both adapters)

- **`World`:**
  - Gains `workflows: Vec<(key, worktree, stage)>`.
  - The sandbox writes `WORKFLOW_STATE.json` into each worktree, and the mock puts the stage on
    its fixtures.
  - Branches come from the world (`main` for the root, the worktree's name otherwise, as
    `git worktree add -b` makes them). The mock's activity fixtures must be aligned to that.
- **`activity_follows_the_world`:** `(project resolved name, worktree, branch, workflow.stage)`
  for configured `Available` worktrees only; `Missing` ones are absent.
- **`working_iff_build_or_busy_session`:** with `daemon_status != Connected`, `working`
  equals `build.state == Running`. On the mock (Connected) it holds vacuously, or via a
  `World.server` flag.
- **`recovery_is_quiet_without_a_server`:** NeverStarted implies `daemon_recovery == healthy()`
  and `daemon_restart` is `Err(Unavailable)`.
- **`perf_lease_clears`:** `perf_snapshot` is `None` before subscribe and after unsubscribe.
  The sampling itself is real-only, with one test waiting past `FIRST_TICK_DELAY`, which runs a
  real `sysinfo` scan.
- **Real-only tests:**
  - A UBT fixture in `<sandbox>/ubt/Log.txt` with `-Project=<sandbox wt>/MyGame.uproject` lights
    that lane's bar.
  - The UBT engine never opens the live log on a sandbox; assert the path is under the root.
  - `health_list` is empty.

### 4g. Sizes and risks

- **Sizes:**

  | Change | Lines moved | Lines new |
  |---|---|---|
  | Activity to core | ~4,100 | ~150 of adapter |
  | Perf to core | ~3,300 | — |
  | `SessionKey`, `normalize_cpu`, `PaneProcessInfo`, `cmd_of` | ~80 | — |
  | RealBackend and tests | — | ~300-400 |
  | Health, if forced | 600 | — (or 3,500 plus the engine) |

  Medium-large overall, but mechanical.
- **Behaviour identity:**
  - The worktree TTL cache, the drive `data_version` skip and UBT staleness must move unchanged.
  - Keep the process-form wrappers in Tauri calling the explicit forms. That is the same
    pattern as #122 `save_to(&user_config_path()?)`.
  - A `Default` left on `UbtEngine` or `ActivityEngine` in core would silently reintroduce
    `%LOCALAPPDATA%`.
- **Tauri test churn:**
  - About 1,000 lines of activity, progress and workflow tests move with the code.
  - `roots.rs` tests need a non-`FakeHerdr` fake.
  - The engine-backed `working_keys` test stays.
  - `crate::activity::lock` is imported by `agent_updates`, `drive.rs`, `perf_source.rs` and
    `roots.rs` (all already `keitora_core::locks`). Keep `activity::lock` as a re-export or
    repoint those 4 imports.
- **Test-support:**
  - `FakeProbe` is `pub(crate) cfg(test)`. If backend-real tests need it, expose it behind a
    core `test-support` feature (the #113 pattern, absent from release builds), or add a public
    `UnavailableProbe`, which production sandboxes need anyway.
- **Live-path guard:**
  - Core tests run under `live-path-guard`.
  - Activity tests that build a registry must use `load_from` and temp dirs. The old
    `UserConfig::load` path panics there, which helps.
  - Perf and sampler tests read the real process table: light, but they add to the
    no-heavy-runs budget.
- **P8:** activity runs on the worker every 2.5 s. That is N git `HEAD` reads, bounded workflow
  walks (`MAX_DISCOVERY_DEPTH`), one UBT tail and one read-only drive query per DB. Measure it
  like #113's poll (about 2.8 ms per tick).
