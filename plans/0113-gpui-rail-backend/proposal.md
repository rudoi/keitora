# 0113 — rail reads on the real backend

Task #113, lane B (`plans/gpui-poc-completion.md` P4 slice "rail reads"; P5; ADR 0001). Research:
`research/rail-reads.md` (dependency map, cited). Builds on #101 (`keitora-core`) and #102
(`RealBackend`, sandbox, contract suite).

## Goal

On `--backend real` against a Sandbox home, the rail shows real **projects, worktrees, sessions and
daemon status/stats**, and updates live. Sessions come from the sandbox's task DBs (hook rows)
reconciled with the app's **isolated** herdr server, never the live one. Everything the rail needs that
still lives in `src-tauri` moves into `keitora-core` by #101's pattern (behind `EmitSink`, `src-tauri`
re-exports, behaviour identical). The contract suite gains these reads on both adapters.

## Scope

**In**
1. **Shared session types → core** (`keitora_core::session`): `SessionKey`, `Generation`,
   `StatusPayload`, `DaemonStats`, `SessionHint`/`session_hint`, `normalize_cpu`/`uptime_from`; the
   herdr agent-list types and parsers (`AgentInfo`, `AgentSession`, `AgentSessionKind`,
   `parse_agent_list`, `parse_agent_info`) → `keitora_core::herdr_agents`. `src-tauri` re-exports.
2. **The session engine → core** (`keitora_core::engine`: mod, derive, model, turns, writer, gate,
   evidence) and `reconciled_sessions_in`/`Reconciled` (`keitora_core::sessions`). Two seams replace
   its Tauri/backend couplings: `LivePanes` (replaces the weak `PtyBackend`) and `Spawner` (default
   std thread; `src-tauri` injects `tauri::async_runtime::spawn_blocking`). A `test-support` feature
   exposes the shared test helpers (`FakeEvidence`, `ingest_settled`, `new_for_test`, `model::obs`)
   that `src-tauri` uses in ~59 places. Done as **one mechanical commit** (move + re-exports, green)
   before any behaviour change.
3. **Daemon reads → core** (`keitora_core::daemon`): a pure `status_payload(inputs)` that Tauri's
   `build_status_payload` wraps unchanged; `sample_process_stats` (adds `sysinfo`); the stats/status
   emit rule (change + 30 s heartbeat) shared with Tauri's status loop; a read-only
   **`HerdrProbe`** trait (`status()`, `agent_list()`, `server_pid()`, `log_path()` — **no stop,
   start, spawn or kill**); and a `RailPoller` that, per tick, probes status, samples stats, feeds the
   engine from `agent list`, and emits `daemon://status` / `daemon://stats` / `sessions://changed`.
4. **The isolated server, safely** (`gpui/terminal`): `PatchedSession` exposes a read-only runner,
   its pid and log path; the allowlist gains the read-only `["agent","list"]` shape; **`pane_env`**: the
   sandbox's `KEITORA_HOME`/`KEITORA_CONFIG_HOME` are passed to the isolated server (and so its panes)
   as data, checked by a new guard (absolute, under the sandbox root, never under a live home). Only
   then does `--backend real` accept `--terminals isolated-patched`.
5. **RealBackend**: an engine per backend over the sandbox (evidence from the sandbox registry, its
   `status.db` under the sandbox home); `EngineSessions: SessionSource` (engine views + terminated flags
   read-only from `<sandbox>/home/herdr/resume.db`) replacing `NoSessions`; real `sessions_list`,
   `daemon_list_sessions`, overview rows, `daemon_status`, `daemon_stats`; `daemon_recovery` a
   synthesized healthy payload while a server is attached; `attach_herdr(probe)` late-binds the
   server (the backend is built before the focus view starts it); the bridge maps the new events.
6. **Contract suite**: `World` gains hook-session rows; the contract checks `sessions_list` and the
   overview's rows (worktree + state) and that `daemon_status`/`daemon_stats` answer well-formed on
   both adapters.

**Out**
- Launching, terminating, resuming sessions, `stop_all_sessions` (#103); drives (#104); health and
  activity (#115); deps (#116); the board (#114).
- `HerdrBackend`, `StatusLoop`, supervisor, watchdog, recovery, keymap, `ResumeStore`, herdr `env`
  stay in `src-tauri` (lifecycle/write paths). The Tauri status loop keeps using the moved pure helpers.

## Safety (herdr)

- The GPUI app links none of `src-tauri/src/backend/herdr`. Core's `HerdrProbe` has no stop/start/
  spawn/kill method; its only implementation is built in `gpui/app` from the isolated
  `PatchedSession`'s runner (allowlist + `check_argv`). No GPUI code path names the live server.
- `clippy.toml` in `gpui/backend-real` adds the process-env paths the engine could reach:
  `keitora_tasks::status_db_path`, `RegistryEvidence::new` (the process registry).

## Decisions proposed (to settle at Refine)
1. **GPUI keymap empty this slice:** with a server attached and no agents launched (#103), the engine
   is ready and hook rows read `offline` — identical to the Tauri app with no agents.
2. **No server (Rail view, `--terminals mock`):** `daemon_status` = Disconnected ("no private herdr
   server"), engine link Unavailable, rows read stale-as-written.
3. **`SessionsChanged`** from the engine subscriber plus a per-tick `session_revision` poll of the
   sandbox project DBs (the Tauri app uses an fs watcher).

## Risks
Env leak into isolated panes (mitigated by `pane_env` and the CLI gate); process-env paths reachable
from GPUI (clippy ban + tests); drift between `StatusLoop` and `RailPoller` (shared builder, emit rule,
snapshot); a large mechanical move (one commit, re-exports, green); `agent list` output of the fork
binary (fixture-tested, never against the live server); the engine's `turns` writing to a task DB for
driven keys (no drives in a sandbox: harmless, noted).

## Complexity
Large. One proposal + sequenced stage files.

## Refine cycle 1 — binding revisions (supersede Scope items 2–5 above)

A read-only fact-check + adversarial review: 3 facts wrong, 9 risks/gaps. The design changed
materially (a sharper cut), recorded here; a second cycle follows once the orchestrator lifts its
halt.

**Facts corrected.** The engine move is ~4,400 lines, not ~4,000. The isolated guards already make
read-only calls to the live server (`isolated/session.rs:233-238`, `guards.rs:892`): "no GPUI path names
the live server" becomes "the only live-server calls are the guards' read-only checks". The
`impl LivePanes for Arc<dyn PtyBackend>` adapter is an orphan-rule error, and an attach-time `Arc`
would leave the engine's `Weak` dead (silently undercounting the quit prompt).

**Why a sharper cut.** With no agents launched in GPUI (that is #103), the engine, `agent list`,
`HerdrProbe`, `RailPoller` and `pane_env` show nothing new: a server only turns stale rows into
`offline`, and only in the Focus/Board views. `pane_env` and `--terminals isolated-patched` exist to
run sessions in sandboxed panes — #103's charter ("Session panes on the real backend … sandboxed per
R1"). ADR 0001: "each slice moves only what that surface needs".

**Decided cut for #113 (rail reads):**
- Shared session types → `keitora-core` (`SessionKey`, `Generation`, `StatusPayload`, `DaemonStats`,
  `SessionHint`/`session_hint`, `SessionSummary`, `normalize_cpu`, `uptime_from`) and a pure
  `status_payload(inputs)` that Tauri's `build_status_payload` wraps unchanged; `src-tauri`
  re-exports; behaviour identical.
- `reconciled_sessions_in` → core over an engine-free views type (`SessionViews { ready, views }`),
  `src-tauri` adapting `engine.views()` to it; reads open the task DB **read-only**.
- RealBackend: `sessions_list`, `daemon_list_sessions` (empty: no panes), overview rows — hook rows
  from the sandbox task DBs, returned as written and flagged `stale` (no server attached, exactly the
  Tauri "engine not ready" path); `daemon_status` = Disconnected, reason "no private herdr server",
  `restartable: false`, `session_count: 0` (the quit prompt must not offer Stop); `daemon_stats` =
  default; `daemon_recovery` stays Unavailable.
- `SessionsChanged` from a session-revision poll of the sandbox project DBs, at most one per tick
  (merged), off the registry worker, on a poller thread holding `Weak<State>` and stopped from
  `Drop for RealBackend`; idle cost recorded against P8.
- Contract: `World` gains hook rows (mock rows carry `stale: true`); contracts compare
  `(project, worktree, state, stale)` for `sessions_list` and overview rows; `daemon_status` answers
  well-formed on both; one `SessionsChanged` after a hook row changes.

**Moved out (to propose to the orchestrator):**
- A refactor-only task: the engine → core with `LivePanes` (held strongly, adapter holding
  `Weak<dyn PtyBackend>`) and `Spawner` (src-tauri injects `spawn_blocking` in the same commit),
  `test-support` feature (`cfg(any(test, feature = "test-support"))`, checked absent from release by
  `cargo tree -e features`), no env-reading constructors in core (`RegistryEvidence::new` and the
  `status_db_path` wiring stay in src-tauri), Tauri identical.
- #103: `HerdrProbe`, `RailPoller`, `agent list`, `pane_env`, isolated-patched with the real
  backend, the keymap, terminated flags, the engine on GPUI, publishing `status.db` only under a
  sandbox (never with `--live-home`).

### Decisions
1. Empty keymap — moot this slice (no engine on GPUI); `session_count` pinned to 0 and tested.
2. No server — Disconnected, "no private herdr server", `restartable: false`, rows stale-as-written:
   the only state the contract can check hermetically (P5, P6).
3. `SessionsChanged` — revision poll (no new Windows fs watcher in the POC), merged to one per tick,
   P8 cost recorded.

## Refine cycle 2 — binding revisions (supersede cycle 1 where they conflict)

The second read-only review ran after the halt, on gpui-poc `71e46b9c`, with #122's
explicit-path API and live-path guard in place. It found 4 wrong facts, 1 missed regression,
5 misses and 4 risks. The design keeps cycle 1's shape and gets smaller. Decisions are taken
here, as the brief asks.

**Facts corrected**
- No isolated herdr server exists on `--backend real` in any view. `real_backend_rules`
  accepts only `--terminals mock` (`gpui/app/src/cli.rs:697`), and the Rail view refuses
  herdr terminals (`cli.rs:652`).
- The sandbox has no herdr server: `Sandbox::build` writes a registry, repos and empty
  homes. The only isolated server is the perf `PatchedSession`, under
  `%TEMP%\keitora-gpui-perf`, and starting it needs the live server reachable.
- Tauri's fs watcher watches only the active project's DB (`host.rs:2176`) and opens it
  read-write. Tauri's `sessions_list` also opens read-write (`tasks.rs:121`). The GPUI
  poller reads every sandbox project, read-only: a deliberate superset with a P8 cost
  (below).
- The research's per-file engine line counts are stale. The ~4,400 total stands; it
  matters only for the moved-out refactor task.

**Decision A — sessions are the sandbox's hook rows, not herdr's (a recorded departure
from the brief's "sessions come from herdr").**
- Getting herdr's view now would mean:
  - lifting the mock-terminals-only rule;
  - adding `pane_env` (isolated panes inherit the live `KEITORA_HOME`);
  - a new allowlist shape for `agent list`;
  - a reachable live server.
- And with no agents launched (#103) it shows less: once the engine is ready, every lane
  reads `offline`. That hides the only real signal there is, the hook state.
- With hook rows, each lane shows its hook state marked stale, exactly Tauri's "no herdr
  link" path. It updates live, which can be smoked by hand with `keitora session busy` in a
  shell opened from the rail (the shell carries the sandbox env).
- Grounds:
  - ADR 0001: each slice moves only what its surface needs.
  - P6: the isolated server belongs to the sandbox's real terminals, which #103 owns.
  - P5: only the server-less state can be checked hermetically on both adapters.
- The herdr branch is still built and tested now. The session read takes
  `views: Option<&HashMap<String, StatusSession>>`, and a backend-real test passes
  `Some(empty)` and checks that rows read `offline`, so #103 plugs its views in.

**Decision B — `daemon_status` is `NeverStarted`, not `Disconnected`.**
- Disconnected sends every Running pane to `DaemonDown` and blocks input
  (`gpui/terminal/src/pane_status.rs:80,139`), which would freeze `--backend real
  --view focus` with mock panes.
- `DaemonInfo::never_started()` is the truth: no server was started. `session_count: 0`,
  `restartable: false`; the dock hides.
- `daemon_stats` is `DaemonStats::default()`. `daemon_recovery` stays Unavailable.

**Decision C — no type moves in this slice.**
- `SessionKey`, `StatusPayload`, `SessionSummary`, `status_payload` and the rest have no
  consumer here: status is a constant, stats are the default, hints are empty. They move
  with #103's poller (ADR 0001).
- What moves to core is what the rail needs:
  - `reconciled_sessions_in` (rows, drivers, the configured-worktree filter, the overlay)
    over `Option<&views>`, in `keitora_core::projects::sessions`, with tests;
  - `HookRows: SessionSource` (no herdr link: rows as written, stale; no terminated
    flags), replacing `NoSessions`.
- src-tauri keeps a three-line `reconciled_sessions_in(local, &ProjectViews, ..)` wrapper,
  which passes `views.ready.then_some(&views.views)` and keeps the `log::debug!`. Zero
  churn for its four other callers; behaviour identical.

**Decision D — the sandbox carries hook rows.**
- `World` gains `sessions`, a list of `(project key, worktree, state)` over configured
  worktrees only. The mock does not filter unconfigured rows; that filtering is a
  real-only test.
- `Sandbox::build` writes them to each project's task DB (`home/<key>/tasks.db`) through
  `LocalStore::open` + `session_upsert`. `World::scenario` puts them in the mock's
  projects.

**Decision E — `SessionsChanged` from a revision poller.**
- It runs on its own thread, holds `Weak<State>`, and waits on a stop channel with
  `recv_timeout` (period 2.5 s, the mock's activity poll). `Drop for RealBackend` sends
  stop and never joins.
- The first tick only sets the baseline. A tick that sees any project's
  `session_revision` change emits one `SessionsChanged`.
- A missing DB reads as revision `""` and is retried each tick.
- The DB set is cached and refreshed only when the registry file's mtime changes, so an
  idle tick is N read-only opens of small DBs (P8: measured and recorded).
- `poll_once()` is synchronous, for tests. Each tick runs under `catch_unwind`, and a
  panic is recorded in a flag the tests assert on, because a guard abort or panic on a
  background thread would otherwise go unheard.

**Decision F — contract.**
- `sessions_follow_the_world` checks `(project, worktree, state)` of `sessions_list` and the
  overview rows against the world.
- `stale_iff_no_server`: each row's `stale` equals `daemon_status().state != Connected`.
  The mock world stays Connected and non-stale; the real backend is NeverStarted and stale.
- `daemon_status_is_well_formed`: not Connected implies `session_count == 0 &&
  !restartable`.
- `a_hook_change_tells_sessions_changed`: `Subject` gains
  `set_hook(key, worktree, state)` (mock: a scenario change that emits; real: a write
  through `LocalStore::open` on the sandbox DB) and `tick()` (real: `poll_once`; mock:
  no-op).
- `skeleton_surfaces_answer_empty_or_unavailable` changes accordingly.

**Decision G — guard and lint.**
- Every read goes through `State::load()`, which is filtered to the sandbox. So a project
  whose task DB defaults under `~/.keitora` never reaches a resolver: `filter_registry`
  drops it.
- `keitora_core::projects::stores::registry` (`UserConfig::load`) joins the backend-real
  clippy bans.
- No `status_db_path`, `keitora_home` or `resolve_active` anywhere in the new paths.

## Implementation notes

- **P8 idle cost of the session poll:** one tick (3 projects, 2 task DBs, read-only opens
  plus a revision query, registry stat) measured **~2.8 ms in a debug build**. At one tick
  per 2.5 s that is ~0.1% of one core: within budget.
- **Screenshots** (`--backend real --sandbox <scratch> --view rail --screenshot`, dark and
  light), checked by eye:
  - The standard world's hook rows show on the active project's lanes: `proj` idle,
    `alpha` busy, `charlie` missing.
  - The overview cards show their session dots, and `shared-tools` has a waiting badge.
  - The herdr dock is hidden (NeverStarted).
- **Manual smoke owed (live updates):** open a shell from a rail lane on
  `--backend real --sandbox`, run `keitora session busy` there, and watch the lane change
  within ~2.5 s.

## Quality pass — outcomes

`/code-review high` (3 important, 5 nits) and `/simplify` (4 angles); all real findings
fixed in one commit.

**Fixed**
- The poll resolves the DB list every tick (a project's `keitora.toml` can move its DB).
- An unreadable registry skips the tick and keeps the last revisions.
- The baseline goes first on the worker, ahead of the rail's first read.
- Ticks run as worker jobs, so registry reads stay on one thread.
- A panicking tick keeps the last revisions.
- Test teardown drops the backend before its sandbox.
- The poll's end is tested by dropping the backend.
- The mock refuses a hook for an unconfigured worktree.
- Helpers: `Sandbox::write_hook`, `SessionState::as_str`, `DaemonStats::stopped`,
  `open_task_db`.
- Removed: a duplicate test and helpers, and stale module docs.

**Skipped (with reason)**
- Pre-checking the task DBs' and WAL files' modification times before opening them:
  measured at ~0.1% of one core already.
- A configurable poll period for tests: the background tick can't change the contract's
  outcome (one event either way).
- A core `project_sessions` helper shared with the overview: the overview's open is inside
  `project_overview`'s own read-only path, and two call sites don't warrant the indirection
  yet.
- Pre-existing "slice" wording in untouched docs: left alone.
- Trimming the src-tauri wrapper's doc: still accurate for the engine-backed case.

**Validation:**
- fmt;
- clippy ×3;
- `cargo test --workspace` 5063 passed, guard armed, overrides unset;
- `yarn test` 1475 passed;
- perf deferred to orchestrator quiet pass; the poll tick was measured above.
