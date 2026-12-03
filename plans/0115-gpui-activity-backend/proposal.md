# 0115 — activity, perf and server-less health/daemon surfaces on the real backend

Task #115, lane B (`plans/gpui-poc-completion.md` P4 slice "activity and health"; P5; P6;
ADR 0001). Research: `research/activity-health.md` (cited dependency map). Builds on #113
(session reads, poller on the worker) and #122 (explicit paths, live-path guard, bans).

## Goal

On `--backend real --sandbox`, the rail's activity (branch, workflow stage chip, UBT build
bar, working dot) and the perf overlay work, and the daemon/health/recovery surfaces answer
truthfully for a backend with no herdr server. Every server action refuses unless the backend
holds an isolated server, and a test proves it. What the surfaces need from `src-tauri` moves
into `keitora-core` by #101's pattern: behind `EmitSink`, `src-tauri` re-exports it, and its
behaviour stays identical.

## Scope

**In**

1. **Activity to core** (`keitora_core::activity`).
   - `workflow`, `branch` and `progress/{mod,ubt,tail,procs}` move as they are.
   - A new `ActivityEngine` is split out of `mod.rs`:
     - `new(ubt_log: Option<PathBuf>, probe: Arc<dyn UbtProbe>, stores: Arc<ReadStores>)`.
     - **No `Default`**, so `%LOCALAPPDATA%` can't come back unseen.
     - `compute(worktrees, busy)`, `enumerate_worktrees_in(&UserConfig)` and
       `busy_keys(views)`; the worktree TTL cache moves with it.
     - A public `UnavailableProbe` (no process scan).
   - Core gains the `sysinfo` and `log` dependencies.
   - src-tauri keeps:
     - `ActivityState`, whose `Default` wires `ubt_log_path()`, `SysinfoProbe` and
       `stores::shared()` exactly as today;
     - the process-registry `enumerate_worktrees`, the engine-view `working_keys`, the
       command, and its engine-backed test.
2. **Perf to core** (`keitora_core::perf`).
   - `attribute`, `history`, `roots`, `sampler`, the types, `Lease`, `PerfShared` and
     `NoSource` move.
   - `SessionKey` and `normalize_cpu` move to `keitora_core::session`, and `PaneProcessInfo`
     and `cmd_of` to `core::perf`. This is the type move #113 deferred; perf rows key on it.
   - `PerfSource::pane_process_info` returns a core error carrying `not_found`;
     `HerdrPerfSource` maps `HerdrError`.
   - A core `start_sampler` holds the thread spawn; the Tauri commands become thin wrappers.
   - The `roots` tests use a core fake `PerfSource`, plus one Tauri adapter test for the error
     mapping.
3. **RealBackend.**
   - `worktree_activity`: a worker job over `State::load()` → `enumerate_worktrees_in` →
     `compute(wts, &∅)`. Nothing is busy, because no server confirms sessions; that is
     Tauri's "engine not ready".
     - The UBT log comes from the `Home`: `<sandbox>/ubt/Log.txt` on a sandbox, and
       `ubt_log_path()` (one `#[allow]`) on `--live-home`.
     - The probe is `UnavailableProbe` on a sandbox and `SysinfoProbe` on live.
     - It uses its own `ReadStores`.
   - `perf_subscribe`, `perf_unsubscribe` and `perf_snapshot`: the core sampler with
     `NoSource`. `State` is the sink, mapping `perf://snapshot` to `Event::PerfSnapshot`.
     - The worktree roots are kept fresh by the activity jobs, so registry reads stay on the
       worker.
     - The lease is released on drop.
   - `daemon_recovery` is `DaemonRecovery::healthy()` (Tauri without herdr), and
     `recovery_resume_now` is a no-op.
   - `health_list` and `attention` stay empty, as in Tauri before the monitor starts.
4. **Server actions refuse without an isolated server.**
   - `RealBackend` holds a closed `ServerTarget`: `None` today, or
     `Isolated(Arc<dyn IsolatedControl>)`. `IsolatedControl` can only be built from the
     guarded isolated server, which #103 provides.
   - `daemon_restart`, `stop_all_sessions` and (once real) recovery starts refuse unless the
     target is `Isolated`.
   - A test proves the refusal: no call reaches the target, and no status or recovery event is
     sent.
5. **Sandbox and world.**
   - `World` gains workflow stages.
   - The sandbox writes `WORKFLOW_STATE.json` into worktrees and creates `<root>/ubt/`.
   - The mock's activity fixtures follow the world's branches and stages.
6. **Contract.**
   - `activity_follows_the_world`: project, worktree, branch and stage for configured
     `Available` worktrees.
   - `working_iff_build_or_busy`: without a connected server, `working` equals a running build.
   - `recovery_is_quiet_without_a_server`.
   - `perf_lease_clears`.
   - Real-only tests:
     - a UBT log fixture lights a lane;
     - the sandbox never opens the live log;
     - perf samples once subscribed.
7. **Clippy bans** (backend-real):
   - `keitora_core::activity::progress::ubt::ubt_log_path`;
   - `keitora_core::projects::stores::shared`;
   - the activity process-registry forms;
   - and a note for `HerdrEnv::resolve` / `from_process` / `with_exe_and_home` (they write
     `config.toml`): unreachable from GPUI today, banned when they move.

**Out (a recorded departure from the brief)**
- **The health monitor's move.** `HealthInputs` is built from about 8 session-engine types plus
  `hooks`, `watchers` and `deps`. Its real inputs read live `~/.claude` and `~/.codex` and run
  PATH `keitora`; its remedies write hooks.
  - Moving it means moving the ~4,400-line engine first (the refactor task #113 moved out).
  - On GPUI it would show nothing: there is no engine, no link and no turns.
  - ADR 0001: a slice moves what its surface needs.
- **The watchdog, recovery machine and driver, supervisor, headroom and lifecycle.** They
  exist only around a running server; the server is #103's. `ServerTarget` is the seam they
  will act through.
- **The agent half of the working dot** (engine views, herdr) and attention's latch rules.

## Decisions (proposed)

1. Move activity and perf, not health or recovery (ADR 0001, P5, P6). The surfaces that work
   server-less get real data; those that need a server answer as Tauri does without one.
2. No `Default` on the core engines. The live log and probe are wired only in src-tauri's
   wrapper and `Home::live` (#122's explicit-path rule).
3. The server action guard is a type (`ServerTarget`), not a runtime string check, so no code
   path can name the live server.

## Risks

- The size of the mechanical move (~7,400 lines with tests): done as move commits with
  re-exports, each green.
- Behaviour identity: the TTL cache, the drive `data_version` skip and UBT staleness move
  unchanged.
- `activity::lock` users: re-export it.
- The perf sampler reads the real process table in tests (light).
- P8: the activity tick cost is measured, like #113's poll.

## Complexity

Large. Sequenced stage files.

## Refine cycle 1 — binding revisions (supersede the sections above where they conflict)

A read-only fact-check and adversarial review found 5 wrong facts, 3 contradictions and 10
risks. All are folded in here.

**Facts corrected**
- **Health findings without herdr.** Tauri starts the health monitor whatever the PTY backend
  (`pipeline.rs:476-486`). With no link, `evaluate` still runs `hooks_missing`,
  `codex_project_untrusted`, `version_skew`, `unconfigured_sessions`, `worktree_identity` and
  `pipeline_stalled`. An empty GPUI `health_list` is therefore a **parity gap**, logged against
  P1 (cutover parity), not parity.
- **What the brief means by "health monitor".** The brief defines it as the herdr watchdog plus
  the memory-gated recovery logic, not `src-tauri/src/health`. The departure is restated below in
  those terms.
- **`progress` can't move as is.**
  - `UbtEngine` has a `Default` that wires the live log (progress/mod.rs:186).
  - `ubt.rs:25` calls `dirs::data_local_dir`.
  - `procs.rs:14` imports Tauri's `cmd_of`.
  - All three change in the move: no `Default`s, and `ubt_log_path` stays in Tauri.
- **Smaller corrections.**
  - `cmd_of` has 4 call sites.
  - Branch reads are cached for 30 s; workflow discovery runs every 30 s, or 300 s once a file
    matches.
  - Only `ipc.ts:474` names `worktree_activity`.
- **`busy_keys` stays out.** It does not move: `compute` takes `&HashSet<String>`, and the
  engine-view `working_keys` stays in Tauri.

**Binding design**
1. **Order of moves.**
   - `SessionKey`, `normalize_cpu` → `keitora_core::session`.
   - `cmd_of` → `keitora_core::procs`, which avoids an activity↔perf module cycle.
   - Then activity, then perf, then the recovery policy (item 8).
   - Each move is one green commit with Tauri re-exports.
2. **No live-path wiring in core.**
   - `UbtEngine` and `DriveCache` lose their `Default`s in core; Tauri constructs them
     explicitly with `ubt_log_path()`, `SysinfoProbe` and `stores::shared()`.
   - `ubt_log_path` stays in Tauri. `Home::live` gets the live log via `dirs::data_local_dir`
     under its existing `#[allow]`.
   - Core gains `sysinfo` (0.37, `default-features = false, features = ["system"]`) but not
     `dirs`.
   - `branch.rs:224`'s backdated `Instant` is fixed as it moves.
3. **Activity on RealBackend.**
   - The engine takes a `worktrees_or(load_and_enumerate)` closure, so the registry load runs
     only when its 5 s cache expires.
   - The backend's own `ReadStores` is pruned to the current DBs each tick. Open SQLite handles
     must never block `Sandbox::reset` or a temp-dir teardown.
   - `UnavailableProbe` reports a constant `seq: 1`.
   - P8 is measured on the sandbox and estimated for `--live-home`'s worst case (discovery up to
     2,000 dirs per worktree; a full process scan while the log is recent).
4. **Perf on RealBackend.**
   - The sink is a `PerfSink` holding `Weak<State>`, not `State`.
   - The roots are seeded by one worker job on `perf_subscribe`, then refreshed by activity jobs.
   - `Drop for RealBackend` releases the lease and wakes the sampler.
   - A NaN CPU is sanitised to 0 before mapping, because JSON `null` would drop the snapshot.
   - `perf_lease_clears` waits for a sample, then polls until it clears.
5. **Server actions: plain refusals now; the type comes with #103.**
   - Backend-real can't enforce "built only from `IsolatedServer`" today: neither crate depends
     on the other.
   - So `daemon_restart` and `stop_all_sessions` refuse with `Unavailable("no private herdr
     server")`. The tests cover a sandbox `Home` **and a non-sandbox `Home`** (the
     `--live-home` shape, over a temp registry), and assert that no status or recovery event is
     sent.
   - #103 adds a sealed `ServerTarget` constructor in the terminal crate.
   - Departure: Tauri's `UnavailableBackend` returns `Ok` for restart and shutdown. GPUI
     tolerates the error on quit (close.rs:121-125) and shows a failure toast on Restart.
6. **Contract shapes.**
   - `World::without_server()` (daemon `NeverStarted`, not restartable) is used by
     `working_iff_build_or_busy` and `recovery_is_quiet_without_a_server`, so they test
     something on the mock.
   - `World` gains workflow stages. The sandbox writes `WORKFLOW_STATE.json` with the worktree's
     branch (`main` for the root, the worktree's name otherwise).
   - `World::scenario()` builds the mock's activity rows from the world: branch, stage,
     `Available` worktrees only, resolved project name.
7. **Bans added now** (clippy silently ignores crates that aren't dependencies, so these switch
   on if a dependency ever appears):
   - `keitora_lib`'s `HerdrEnv::resolve`, `with_exe_and_home` and
     `HerdrEnvOptions::from_process`;
   - `keitora_terminal::herdr::HerdrEnv::from_process` and `keitora_terminal::herdr::keitora_home`;
   - `keitora_core::projects::stores::shared`.
   - The clippy output is checked for "does not refer to".
8. **Recovery policy to core** (from the brief's "memory-gated recovery logic"; verified
   separately in refine cycle 2).
   - Moves: the pure recovery machine, its payload, the `Headroom` trait with
     `SystemHeadroom`, and the small value types it needs.
   - Behaviour identical, with Tauri re-exports.
   - GPUI shows nothing new from it (no server, so no death events, so `daemon_recovery` stays
     `healthy()`), but #103's isolated `Executor` reuses it.
   - The watchdog stays in Tauri: it drags `HerdrError`, `cli::ServerStatus` and
     `ServerDeathRecord`.

**Departures, as decided (ADR 0001, P4, P6)**
- The watchdog, the recovery driver and `Executor`, the supervisor and lifecycle stay in
  src-tauri. They act only around a running server, which is #103's.
- The health findings (`src-tauri/src/health`) stay; `health_list` is empty on GPUI (the P1
  gap). Their inputs are built from about 8 session-engine types; they move after the engine
  refactor.
- The agent half of the working dot needs engine views (herdr); it is empty here, as in
  Tauri's "engine not ready".

## Refine cycle 2 — the recovery subset (binding)

A focused read-only review of item 8: the move is **safe**. Behaviour stays identical,
nothing from the herdr runtime comes along, and no impl breaks the orphan rule.

- **Moves, about 5,500 lines including tests:**
  - `recovery/machine.rs` and `payload.rs`;
  - `headroom.rs` (the `Headroom` trait, `SystemHeadroom`, `HeadroomSnapshot`,
    `MemoryPressure`);
  - the small types it needs, each with its inherent impl:
    - `ServerInstance`, `Generation` and their ops tests;
    - `ServerStartHow`;
    - `DeathEvent` and `DeathSource`;
    - `ReconcileOutcome`.
- **Each old path keeps a `pub use`.** Two `From` impls stay in src-tauri; they're legal
  because the `Self` type is local.
- **`FakeHeadroom` stays in src-tauri** (it is `cfg(test)`), implementing core's trait.
- **Core gains** the `windows` crate (0.58, `Win32_System_SystemInformation`), the same version
  already in the tree.
- **Needs care:** imports left unused under the deny-warnings lints (ops.rs's serde), and intra-doc
  links that point back to src-tauri items.
- **`RecoveryPayload` matches `DaemonRecovery` on the wire**, so #103 can convert through serde.
- The recovery driver, `Executor`, gate and watchdog stay in src-tauri (runtime).

## Sequencing

See `000-prompt.md`. Stage 1 (`SessionKey`, `normalize_cpu`, `cmd_of` into core) is done:
`05f2e494`.

## Implementation notes

- **P8:** one `worktree_activity` read on the standard sandbox (3 projects, the worktree
  list within its TTL) measured **~0.47 ms in a debug build**. The rail polls every 2.5 s.
- **Screenshots** (`--backend real --sandbox <scratch> --view rail`, dark and light),
  checked by eye:
  - each lane shows its branch (`main`, `alpha`);
  - `alpha` carries the IMPLEMENTING stage chip;
  - the herdr dock stays hidden.
- **Disk:** mid-task, D: hit 0 bytes free across all lanes. Only this worktree's
  `target/debug/incremental` was removed; the orchestrator made it a standing rule.

## Quality pass — outcomes

`/code-review high` (2 important, 3 nits) and `/simplify` (all four angles, one pass) ran.

**Fixed**
- `worktree_activity` returns an error when the registry can't be read, and keeps the last
  good worktree list: `ActivityEngine::try_worktrees` caches only a success. The perf roots
  and store pruning refresh only on a real re-enumeration.
- `UnavailableProbe` hands out an increasing `seq`, so a sandbox build always gets the long
  quiet window.
- `perf_unsubscribe` runs on the worker, after any subscription still queued there. `Drop`
  releases both immediately and again on the worker.
- The sandbox writes workflow files only for worktrees that exist.
- A non-finite CPU reading is 0 at its source (`normalize_cpu`, the sampler's machine CPU),
  so GPUI's `finite()` scrub is gone and Tauri no longer sends `null`s either.
- Other fixes:
  - `State.me` is dropped; the perf sink captures a `Weak` of the backend's state.
  - `perf_subscribe` seeds roots without a full activity pass.
  - `WtRef::root()` replaces two copies of the same mapping.
  - Section headers and a doc comment that had drifted onto the wrong function are fixed.
  - The recovery contract checks the resume no-op it documents.

**Skipped (with reason)**
- A single core `default_ubt_log_path`: it would put a live-path resolver in core, against
  decision 2. src-tauri and `Home::live` each name it once, under their allows.
- Dropping the `activity::lock` re-exports and pointing callers at `locks::lock`: cosmetic
  churn in untouched src-tauri files.
- Collapsing src-tauri's `ActivityState` into a tuple struct: it carries the desktop app's
  wiring, and the pre-existing `list_sessions` side effect belongs to whatever keeps the
  live set fresh.
