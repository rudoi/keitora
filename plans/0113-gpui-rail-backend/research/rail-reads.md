# Research: making the rail's reads real on `--backend real`

Paths are relative to the repo root. `ST` = `src-tauri/src`, `H` = `ST/backend/herdr`.

## 1. How the Tauri app computes each rail read

| Command | Computation |
|---|---|
| `sessions_list` | `ST/tasks.rs:184-190`: `resolve_active()` (process-wide registry) → `reconciled_sessions(engine.views(project))` (`:111-121`) → `reconciled_sessions_in` (`:125-171`): `LocalStore::sessions_list` + `drives_list`, filtered to configured worktrees, `keitora_tasks::overlay_sessions(rows, views.ready.then_some(&views.views), …)`, stamped with `project`. When ready, a row with no view reads `offline`. When not ready, rows come back as written, flagged `stale`. |
| `projects_overview` session rows | `ST/host.rs:89-97` → `keitora_core::projects_overview(&HostSessions)`. `HostSessions` (`host.rs:37-56`) implements core's `SessionSource` (`crates/keitora-core/src/projects/mod.rs:32-47`): `sessions()` = `reconciled_sessions_in(local, &engine.views(project), …)`. `worktrees` (`host.rs:62-70`) works the same way. |
| terminated flags | `SessionSource::terminated_keys` → `PtyBackend::terminated_keys` (`ST/backend/mod.rs:683`) → `HerdrBackend` (`H/mod.rs:3063-3065`) → `ResumeStore::terminated_in` (`H/resume.rs:159-163`) → `LocalStore::terminated_in` (`crates/keitora-tasks/src/local_store.rs:565`). The DB is `<KEITORA_HOME>/herdr/resume.db` (`H/env.rs:619`). Writes go through `set_terminated` (`H/mod.rs:3067-3083`, under the spawn lock). |
| `daemon_status` | `host.rs:1843` → `status_payload_snapshot` (`H/mod.rs:3119-3138`): `explicit_stop`, else `status_loop::snapshot_status` (`H/status_loop.rs:223-234`). That uses the warm cache, else one live `status server` probe. The result goes to `build_status_payload` (`H/mod.rs:1788-1824`), which needs `Supervisor::restart_signal`, `ops.env().log_path()`, the size of the `live` set and `ExeMissing`. |
| `daemon_stats` | `host.rs:1902` → `H/mod.rs:3161-3169`: a cache read of `StatusCache.stats`. The status loop fills it (`H/status_loop.rs:592-616`, `sample_process_stats` `H/mod.rs:1933`, pure helpers `normalize_cpu` / `uptime_from` `ST/backend/mod.rs:430,437`). |
| `daemon_recovery` | `host.rs:1857` → `exe_missing.overlay(recovery.snapshot())` (`H/mod.rs:3140-3143`). |
| `daemon_list_sessions` | `host.rs:1924-1929` → `agent_session_hints` (`host.rs:1934-1962`). It combines `engine.is_fresh()`, `client.list_sessions()` (`H/mod.rs:3033-3051`: gate admit, `status_loop::session_panes` `:177-200` (cached `pane list`, else a live call), then `summaries_from` keymap×panes `H/mod.rs:2514-2529`), and `engine::running_agent_keys` (`ST/engine/mod.rs:139-156`). |

**Events and their emitters**

- `sessions://changed` has three emitters:
  - The engine subscriber (`host.rs:2282-2284`, fired from `SessionEngine::ingest`).
  - The tasks-DB watcher, on a `LocalStore::session_revision` change (`host.rs:2219-2223`).
  - `session_terminate` (`host.rs:1745-1750`).
- `daemon://status` has two emitters:
  - The status loop (`H/status_loop.rs:669-689`; `STATUS_EVENT` `:59`), when the status changes and on a 30 s heartbeat.
  - `push_status` / `emit_status` (`H/mod.rs:1866-1913`), after reconcile or a restart.
- `daemon://stats`: the status loop's `set_stats` (`H/status_loop.rs:657-666`; `STATS_EVENT` `:57`).
- `daemon://recovery`: `emit_recovery` / `observe_exe` (`H/mod.rs:1838-1862`; `RECOVERY_EVENT` `H/gate.rs:21`) and the recovery controller.
- `health://changed`: the pipeline's health monitor (`ST/pipeline.rs:511-530`). It is not in this slice's scope.
- There is no perf sampler on these events. Perf has its own `perf_source` (`H/mod.rs:3171`).

## 2. Dependency closure

| Module | Lines | `crate::` deps | Tauri? |
|---|---|---|---|
| `engine/mod.rs` | 886 | `backend::herdr::ops::Generation`, `backend::{PtyBackend, SessionKey}` (`:30-31`) | **yes**: `tauri::async_runtime::spawn_blocking`, the default spawner (`:422-424`) |
| `engine/derive.rs` | 623 | `ops::Generation` | no |
| `engine/model.rs` | 452 | `herdr::cli::{AgentInfo, AgentSessionKind, AgentSession}`, `ops::Generation`, `SessionKey` | no |
| `engine/turns.rs` | 1027 | `SessionKey` | no |
| `engine/writer.rs` (status.db publisher) | 589 | none | no |
| `engine/evidence.rs` | 231 | `project_stores` (already core; `ST/lib.rs:39`) | no; but `registry_lookup` (`:173-182`) reads the **process-wide** registry, and `with_parts` (`:66`) is private |
| `engine/gate.rs` | 207 | none | no |
| `engine/tests.rs` | 1586 | `backend::fake::FakeBackend`, `drive`, `dispatch`, `transcript`, `tasks` (from `:620`) | test only |
| `tasks.rs` reconcile part | ~90 | `engine::{ProjectViews, SharedEngine}` | `sessions_list` is a `#[tauri::command]` |
| `H/cli.rs` | 809 | `backend::PtyBackendError` (`map_error`), `ops::{AgentStart, HerdrError}` | no |
| `H/status_loop.rs` | 1821 | `EmitSink`, `DaemonStats`, `StatusPayload`, `deps::floor`, `engine`, `headroom`, plus supervisor, watchdog, recovery, gate, keymap, resume, exe_missing (`:20-37`, `StatusLoopDeps` `:304-332`) | no, but the closure is the whole backend |
| `H/resume.rs` | 963 | `SessionKey`, `crate::transfer::*` (claude dirs) | no |
| `H/keymap.rs` | 1861 | `SessionKey`, `agent`, `cli::AgentInfo`, `ops::{Generation, ServerInstance}` | no |
| `H/env.rs` | 1988 | `paths::keitora_home` (`:630`), `PtyBackendError`, `AgentLaunch` | no; but `resolve` **writes** `config.toml` under the env-derived home (`:672-674`) |
| `H/supervisor.rs` | 1190 | `antigravity_hooks`, `platform::kill_group_kill`, `headroom`, `lifecycle` | no |
| `H/mod.rs` (`HerdrBackend`) | 10317 | everything | **yes**: `new(app: tauri::AppHandle, …)` (`:2004`) |

**Smallest Tauri-free cut**

- **(a) Session rows.** Move the engine (mod, derive, model, turns, writer, gate, evidence) and `reconciled_sessions_in` into core. To do that, also move:
  - `SessionKey` (`ST/backend/mod.rs:71-103`)
  - `Generation` (`H/ops.rs:291-296`)
  - the agent-list types and parsers from `cli.rs` (`AgentSession` `:50`, `AgentSessionKind` `:62`, `AgentInfo` `:70`, `parse_agent_info` / `parse_agent_list` `:291-335`)

  The engine also needs two seams. `PtyBackend` is replaced by a `LivePanes` trait (`live_set_snapshot`, `list_session_keys`) for `attach_backend` / `running_count` / `running_keys_or_all_live` (`engine/mod.rs:841-875`). The Tauri spawner becomes an injected `Spawner`: a std-thread default, with src-tauri calling `set_spawner` (`:928`, make it `pub`) to keep `spawn_blocking`.
- **(b) Daemon status/stats.** Move these to core:
  - `StatusPayload` and `DaemonStats` (`ST/backend/mod.rs:376-424`)
  - `normalize_cpu` / `uptime_from`
  - `sample_process_stats` (adds `sysinfo`)
  - a pure `status_payload(StatusInputs { explicit_stop, restart_signal, log_path, status, session_count, reason })`, which `build_status_payload` then wraps unchanged
  - the `set_stats` emit rule and `engine_snapshot`, generalized to `(SessionKey, pane_id, Generation)` triples

  `StatusLoop` itself stays: its dependency closure is supervisor, recovery and watchdog.
- **(c) Terminated flags.** Read `LocalStore::open_read_only(<home>/herdr/resume.db)` (`local_store.rs:180`) and call `.terminated_in`. Nothing to move; `ResumeStore` stays.

## 3. What the GPUI side has

- `gpui/terminal/src/herdr.rs` already has a typed client: `HerdrClient` (`:596-696`) over a `Runner` (`:421`). It has `server_up` (`:623`), which returns `ServerStatus` with version and protocol (`:487`), and `pane_list` (`:657`). `PaneInfo` (`:496`) carries **no `agent_status`**. The allowlist (`gpui/terminal/src/allow.rs:121-150`) has **no `agent list` shape**. `HerdrTarget` (`:284-303`) only ever names the live server, so it must never be used for this.
- `gpui/stream` is the pane byte-stream transport (`PipePort`), not a control RPC. It cannot list panes or agents.
- Isolated server:
  - `PatchedSession::start(bin, ScratchConfig)` (`gpui/terminal/src/isolated/session.rs:225-288`) runs every guard (`isolated/mod.rs:1-46`).
  - It spawns `herdr server` in a kill-on-close Job (`rules.rs:297-311`), in `%TEMP%\keitora-gpui-perf\<run>`, with `HERDR_SOCKET_PATH` under that home (`target.rs:67-73`).
  - It returns `(PatchedSession, ScratchSource)`. The app boots it in `focus/isolated.rs:162-188` (`PatchedBoot`).
  - It is only started for the Focus and Board views (`gpui/app/src/main.rs:311-319`). `RealBackend::new` runs earlier (`main.rs:277`). So the Rail view never has a server, and the backend needs a **late-bound** handle.
  - `PatchedSession.server` is private. Add `PatchedSession::runner() -> IsolatedRunner` (`guards.rs:577,833-843`, which checks the child is alive before every call), plus `pid()` and the server log path.
- Env inheritance:
  - Isolated panes inherit the server's env, and the server inherits the app's: `server_command` only applies `HerdrEnv` plus the vetted server vars.
  - `check_server_vars` (`rules.rs:279`) admits only `HERDR_*` and `KEITORA_PERF_*`. So a hook in an isolated pane would write to the live `KEITORA_HOME` / `KEITORA_CONFIG_HOME`.
  - Fix: pass the sandbox's `Sandbox::shell_env()` (`gpui/backend-real/src/sandbox.rs:263-268`) as data. Add a `pane_env: Vec<(String, OsString)>` parameter to `Guards::for_process` / `PatchedSession::start`, checked by a new `check_pane_env`. It admits only `KEITORA_HOME` and `KEITORA_CONFIG_HOME`, values must be absolute and under the sandbox root, and anything under a live home is refused (reuse the `IsolatedTarget::new` rules, `target.rs:28-60`). `server_command` then sets them.
  - Only after that can `real_backend_rules` (`gpui/app/src/cli.rs:682-705`, the `:689-691` refusal) admit `--terminals isolated-patched`.

## 4. Herdr safety inventory

**Calls that stop, start or kill a server.** None of these may be reachable from GPUI.

- `HerdrBackend::shutdown` → `Supervisor::stop` → `ops.server_stop()` (`H/mod.rs:3179-3197`, `H/supervisor.rs:525-533`)
- `HerdrBackend::restart` (`H/mod.rs:3199+`), which leads to the recovery driver's `start_server` (`H/recovery/driver.rs:70`) and then `BackendExecutor::stop_and_start` (`H/mod.rs:1561-1586`)
- `Supervisor::stop_and_wait`: `server_stop`, then a **kill by pid** through `killer = kill_group_kill` (`H/supervisor.rs:544-577`, `:151`)
- `Supervisor::start` → `ops.spawn_server()` (`H/supervisor.rs:338-348`; `RealHerdr::spawn_server` `H/real.rs:470-472`; `server_stop` `H/real.rs:463-465`)
- `Supervisor::ensure_ready`, which runs `integration_install` (`H/supervisor.rs:254,286`)
- `kill` / `kill_live`, which close panes (`H/mod.rs:2998,3015`)
- the watchdog → recovery path, on a probe failure

**Where the server gets chosen**

- `HerdrEnv::resolve` uses `crate::paths::keitora_home().join("herdr")` (`H/env.rs:627-636`). That is `KEITORA_HOME` from the process env (`crates/keitora-tasks/src/home.rs:15`). The socket follows from `XDG_CONFIG_HOME` under that home; `HERDR_SOCKET_PATH` is removed if inherited (`H/env.rs` tests `:1845-1908`).
- `HerdrBackend::new` → `RealHerdr::new(env)` (`H/real.rs:58`).
- On the GPUI side, `HerdrEnv::from_vars` / `HerdrTarget::live` choose the live server; `isolated_env` (`target.rs:67`) chooses the isolated one.

**Guarantee for the plan.** GPUI links none of `H/` (only the moved pure pieces). Core exposes a **read-only** trait, `HerdrProbe { status(), agent_list(), server_pid() }`, with no `stop`, `spawn` or `kill` methods. The only implementation RealBackend receives is built in `gpui/app` from `PatchedSession::runner()`. Its calls go through `HerdrClient` (allowlist plus `check_argv`), with one new read-only `["agent","list"]` shape. Other process-wide state to keep out of the GPUI path:
- `keitora_tasks::status_db_path()` (`status_store.rs:110`, env-derived): GPUI must pass `<sandbox>/home/status.db`, or publish nothing.
- `RegistryEvidence::new` (process-wide registry): use an injected lookup over `Home`'s registry.

## 5. Tests that move

**Move:**
- `engine/derive.rs` (28 tests), `model.rs` (6), `turns.rs` (13), `writer.rs` (7), `evidence.rs` (3), `gate.rs` (4).
- The pure part of `engine/tests.rs` (`:189-578`, about 22 tests: staleness, modes, launches, evidence reads, status.db).
- `tasks.rs` reconcile tests (`:438-532`, 4).
- The `cli.rs` agent-list parse tests that go along, and `status_loop.rs`'s `engine_snapshot` tests, if any are pure.

**Stay** (they need `FakeBackend`, `drive`, `dispatch` or `transcript`): `engine/tests.rs:624-1586` (about 27: the `running_count` fallback, the repro and turn rigs), plus all 47 `status_loop` tests (`FakeHerdr`, recovery).

Shared helpers (`FakeEvidence`, `ingest_settled`, `new_for_test`, `model::obs`) are used across src-tauri: `activity`, `bg_notifier`, `dispatch`, `drive_tests`, `health/driver_tests`, `deps/service_tests`, `backend/fake.rs` and `H/mod.rs` (59 uses). Core needs a `test-support` cargo feature that exposes them, enabled by src-tauri's dev-dependencies.

## 6. Recommended cut

**Move to core in this slice** (src-tauri re-exports with `pub(crate) use keitora_core::engine;` and similar, so the 25 `crate::engine` users don't change):
1. `keitora_core::session`: `SessionKey`, `Generation`, `StatusPayload`, `DaemonStats`, `SessionHint` and `session_hint`.
2. `keitora_core::herdr::agents`: `AgentInfo`, `AgentSession`, `AgentSessionKind`, `parse_agent_list`. `cli.rs` re-exports them, and `map_error` stays.
3. `keitora_core::engine`: the whole engine, with two seams. `LivePanes` replaces `PtyBackend` (src-tauri gets an adapter `impl LivePanes for Arc<dyn PtyBackend>`). `Spawner` gets a std default, and src-tauri injects `spawn_blocking`. `RegistryEvidence::with_lookup` becomes public.
4. `keitora_core::sessions`: `reconciled_sessions_in` and `Reconciled`. Add a `EngineSessions { engine, terminated: Box<dyn Fn(&str) -> HashSet<String>> }: SessionSource`; `HostSessions` becomes that plus `client.terminated_keys`.
5. `keitora_core::daemon`: `status_payload` (pure), `sample_process_stats`, `normalize_cpu`, `uptime_from`, and a small `RailPoller`. Each tick it probes `HerdrProbe::status`, samples stats, runs `agent_list` at `engine.due()` into `engine.ingest(engine_snapshot(&keymap_entries, …))`, and emits `daemon://status` and `daemon://stats` with the same change-plus-heartbeat rules. `agent_session_hints` moves too, over `LivePanes`.

**Leave in src-tauri:** `HerdrBackend`, `StatusLoop`, supervisor, watchdog, recovery, keymap, `ResumeStore`, `env`, `drive` and `dispatch`. They are write and lifecycle paths, with no benefit to a read-only rail. `StatusLoop` keeps using the moved pure helpers, so behaviour stays identical.

**GPUI wiring:**
- `RealBackend::attach_herdr(Arc<dyn HerdrProbe>, log_path)` binds the server late. Until it is called:
  - `daemon_status` reads `Disconnected` with the reason "no private herdr server" (Rail view, or `--terminals mock`).
  - The engine link is `Unavailable`, so rows read stale-as-written.
- The GPUI keymap is empty: GPUI launches no agents in this slice. So with a server, the engine is ready and every hook row reads `offline`. That is honest, and identical to the Tauri app with no agents.
- Terminated flags come from `<sandbox>/home/herdr/resume.db`, opened read-only.
- `SessionsChanged` fires on the engine subscriber and on a per-tick `session_revision` poll of each sandbox project DB. `DaemonStatus` and `DaemonStats` come from the poller through `State::emit` (extend the match in `real.rs:136-163`).
- `daemon_recovery` returns a synthesized `Healthy` payload while a server is attached, else keeps `Unavailable`.

**Risks:**
1. Env leak. Isolated panes write to live homes until `pane_env` is enforced. Gate `real_backend_rules` on it, and test the refusal of live-home values.
2. Process-wide paths. `status_db_path()`, `UserConfig::load()` (`stores.rs:98`), `RegistryEvidence::new` and `HerdrEnv::resolve` (which writes `config.toml`) all read env and must be unreachable from GPUI. Add a test or lint (`clippy::disallowed_methods` is already used in `real.rs:62`).
3. Behaviour drift between `StatusLoop` and `RailPoller`. Share the payload builder, the emit rule and `engine_snapshot`, and keep both covered by tests.
4. Moving the engine is a large diff: about 4000 lines, 25 users, and test helpers behind a feature. Do it as one mechanical commit first (re-exports only), then make the behaviour changes.
5. `agent list` against the fork binary. The allowlist shape and the parser must match the fork's output. Verify with a fixture, never against the live server.
6. The engine's `turns` path writes into a task DB for driven keys. There are no drives in the sandbox, so this is harmless, but say so in the plan.
