# Research: the Tauri session lifecycle, and what the GPUI real backend can reuse

Read-only survey at `gpui-poc@1c9d4516`. Paths are repo-relative; `mod.rs` below means
`src-tauri/src/backend/herdr/mod.rs` unless said otherwise.

## 0. Summary

- The Tauri lifecycle is four host commands (`session_launch`, `session_terminate`,
  `daemon_shutdown`/`app_quit_stop`, `daemon_restart`) plus `pty_spawn`/`pty_kill`, over
  `PtyBackend` (`src-tauri/src/backend/mod.rs:489`). "Restart a session" is not a backend
  command: the pane does `pty_kill(gen)` then `pty_spawn(fresh)`
  (`src/components/TerminalPane.tsx:827-857`).
- Almost all real behaviour lives in `HerdrBackend` (`mod.rs:236`, ~11k lines plus ~20 sibling
  modules). It is Tauri-free except its constructor (`mod.rs:1996`, takes `AppHandle`), the
  `AppSink` emit wrapper (`backend/emit.rs`) and the OS notifier (`recovery/mod.rs:130`).
  But it is welded to `crate::hooks`, `crate::engine`, `crate::transfer`, `crate::deps`,
  `crate::host::resolve_agent_launch` and `crate::lifecycle`.
- keitora-core has only the *values and policy*: `SessionKey`, `ServerInstance`/`Generation`/
  `DeathEvent`, the pure `RecoveryMachine` + payload. No herdr client, no launch builder, no
  resume store, no terminate flag store, no supervisor.
- The GPUI side already has its own herdr client (`gpui/terminal/src/herdr.rs`, allow-listed
  and ownership-checked) and its own managed keitora-herdr server lifecycle
  (`gpui/terminal/src/managed.rs`: `ensure`, `stop_for_update`, image-checked "ours").
- Recommended: move the small pure launch pieces into keitora-core (launch resolution, agent
  args, resume decision, pane env, terminate/launch ordering), and drive them in
  `gpui/backend-real` over the GPUI managed server through a narrow ops seam. Do **not** port
  `HerdrBackend`, its supervisor or its `server stop` path. Stop-all = stop the *managed*
  server through `managed::stop_for_update`-style "ours" checks, never the Tauri home's server.

## 1. The Tauri session lifecycle

### 1.1 Host commands (`src-tauri/src/host.rs`)

| Command / helper | Line | What it does |
|---|---|---|
| `spawn_pty` | 1144 | Builds `SessionKey{project, worktree}`, `db_path` via `spawn_db_path` (1189; reserved key needs no project), re-derives the launch from persisted state on **every** spawn (comment 1162-1170), then `spawn_pty_with`. |
| `spawn_pty_with` | 1203 | Explicit `command` → `client.spawn` (plain shell + `pane run`). Reserved key refused (1222). Else `launch_for_spawn(resolve(key), fresh, transfer)` → `client.spawn_agent`. Errors mapped by `spawn_err_kind` (1123): `Recovering` / `Terminated` tokens. |
| `launch_for_spawn` | 1237 | Sets `fresh`; `LaunchPolicy::TransferStrict` only for transfer + Codex. |
| `agent_launch_in` / `agent_launch_with` | 1268 / 1274 | Load `UserConfig`, delegate. |
| `discover_for_launch` | 1285 | `keitora_tasks::discover_cli_cached` (None under test). |
| `agent_launch_with_discovery` | 1301 | **The launch builder.** `cli = resolve_cli(entry, user)`; `path = resolve_provider_path(cli, project, user)` else discovered (Codex/Antigravity only) else `cli.spec().binary`; `autonomy = resolve_autonomy`; `resume_target` = registry entry's `claude_session_id` / `codex_thread_id` / `antigravity_conversation_id`. Pure over `keitora_tasks`. |
| `resolve_agent_launch` / `launch_for` | 1338 / 1346 | Find the registered project whose **resolved** `[project].name` equals `key.project`, check the worktree is listed, return `(cwd, AgentLaunch)`. This is also recovery's `LaunchResolver` (`mod.rs:134`, wired at `mod.rs:2000`). |
| `worktree_exists` / `worktree_listed` | 1375 / 1398 | Recovery's filter: a session in a removed worktree is dropped, not resumed. Unreadable config ⇒ `true`. |
| `pty_spawn` | 1414 | Tauri wrapper; drains the launch trail after a transfer spawn. |
| `pty_kill` | 1717 | `client.kill(key, gen)` — generation-gated. |
| `session_terminate` | 1735 | `terminate_session`, then emits `worktrees://changed` + `sessions://changed` unless the flag failed to persist. |
| `TerminateError` / `terminate_session` | ~1760 / 1771 | `set_terminated(key, true)` **first** (failure ⇒ `NotPersisted`, nothing killed); then `kill_live(key, gen)`; `RecoveryPending/Paused` counts as success. |
| `session_launch` / `launch_session` | 1791 / 1830 | `set_terminated(key, false)` → emit `worktrees://changed` → `spawn_pty(fresh)`. A failed clear spawns nothing. |
| `recovery_resume_now` / `recovery_focus` / `recovery_start_fresh` | 1864 / 1876 / 1889 | Thin calls into `RecoveryHandle`. `start_fresh` returns `false` when recovery doesn't hold the key ⇒ the pane falls back to an ordinary fresh restart (`TerminalPane.tsx:954`). |
| `daemon_shutdown` | 1911 | `client.shutdown()` (Settings → Stop). |
| `daemon_restart` | 1918 | `client.restart()`. |
| `daemon_list_sessions` / `agent_session_hints` | 1925 / 1935 | Quit prompt count: engine's running agents, or all panes while the engine isn't fresh. |
| `should_prevent_close` | 1983 | `!quitting && live_sessions > 0`. |
| `app_quit_keep` / `app_quit_stop` | 1990 / 1998 | Keep: exit, server keeps running. Stop: **`client.shutdown()`** (best effort), then exit. So "stop all" ≡ `daemon_shutdown` ≡ stop the server. |

Frontend usage: `src/lib/ipc.ts:205` (`daemon_shutdown`), `:210` (`daemon_restart`), `:638`
(`app_quit_stop`), `:760` (`pty_kill`), `:772` (`session_terminate`), `:789` (`session_launch`).
`TerminalPane.tsx`: `spawn` (613, `via: "launch"` → `sessionLaunch`), `restart` (827: kill
held gen, clear terminal, spawn), `terminate` (863), `launch` (883), "Recovering" error ⇒ not a
failure (650), "Terminated" ⇒ park (656).

### 1.2 The `PtyBackend` trait (`src-tauri/src/backend/mod.rs`)

| Method | Line | Semantics |
|---|---|---|
| `start` | 492 | Non-blocking connect / boot. |
| `spawn` | 496 | Plain shell session, replaces live same-key; returns strictly greater gen; clears explicit-Stop. |
| `spawn_agent` | 509 | Agent session from `AgentLaunch` (`mod.rs:298`: `cli, path, autonomy, resume_target, fresh, policy`). |
| `attach` / `detach` | 521 / 531 | Output sink binding (not lifecycle, but a restart keeps its attach). |
| `kill` | 629 | Gen-gated: kill of an older gen than the live one is a no-op `Ok`. |
| `terminated_keys` / `set_terminated` | 643 / 647 | Persisted terminate flag; terminated ⇒ never resumed, spawn refused. |
| `set_resume_record` | 651 | Overwrite/clear the stored resume row (transfer). |
| `kill_live` | 672 | Terminate's kill: whatever gen is live **now**, plus drop from recovery. |
| `shutdown` | ~713 | Stop backend, engage explicit-Stop gate (no auto-respawn until `restart`/`spawn`). |
| `restart` | ~726 | Restart backend in background; errors only when herdr is still missing. |
| `recovery` / `recovery_snapshot` | ~735-745 | Recovery handle + `daemon://recovery` payload. |

Other impls: `backend/fake.rs` (tests), `backend/unavailable.rs` (no herdr).

### 1.3 `HerdrBackend` (`mod.rs`)

State (`mod.rs:236-327`): `ops: Arc<dyn HerdrOps>`, `supervisor`, `keymap` (key → pane ids +
gen + cwd), `bridges`, `live` set, `sink: Arc<dyn EmitSink>`, `explicit_stop`, `gate`
(`RecoveryGate`), `recovery` handle + parked driver, `store: Arc<ResumeStore>` (resume ids +
terminate flags, `<herdr home>/resume.db`, `env.rs:604`), `spawn_locks` (one per key),
`launcher: Option<LaunchResolver>`, `engine`, `launch_prep` (hooks).

- **`spawn_agent`** (`mod.rs:2635`): readiness latch → `require_protocol` → `gate.admit(None)`
  → refuse if `store.is_terminated` → `supervisor.require_running` (a spawn never starts the
  server) → `ensure_ready` (integration install, once) → clear `explicit_stop` → `Default`:
  `spawner.resolve` (`mod.rs:812`, `ResumeStore::resolve`) + `spawn_agent_with` (952, takes the
  key's lock) → `launch_agent_locked` (991).
- **`launch_agent_locked`** (991-1120), the command build:
  1. `kind = agent::herdr_kind(cli)`, `name = agent::agent_name(kind, key)` (stable per key).
  2. `prep = (launch_prep)(key, cwd, cli)` = `hooks::launch_prep_for_session`
     (`src-tauri/src/hooks.rs:645`): writes the provider hooks into the worktree
     (`prepare_worktree`), returns env (`KEITORA_PANE` marker, `KEITORA_BIN`, launch-hooks flag;
     `hooks.rs:584`) and Claude `--settings <file>` args (`hooks.rs:597`).
  3. `pane_env = env::pane_env_with(launch.path, original_xdg, herdr PATH, prep.env)`
     (`env.rs:787`): `PATH` = alias dir (Windows `keitora` mirror) + agent exe dir + base
     (Windows: process `PATH`; unix: herdr's `PATH`), user's original `XDG_*`, then prep env.
  4. `evict_key_panes` (869) closes unmapped panes in this cwd holding the agent name.
  5. Loop: `ops.workspace_create(cwd, pane_env)` (`real.rs:265`: `workspace create --cwd C
     --env K=V…`), sleep `SHELL_READY_DELAY_MS`, `args = agent::build_agent_args(cli, autonomy,
     decision)` (`agent.rs:45`) + `prep.agent_args`, `ops.agent_start(name, kind, pane, args,
     timeout)` (`real.rs:369`: `agent start <name> --kind <k> --pane <p> --timeout <ms> --
     args…`). Early exit ⇒ `agent::next_fallback` (resume → continue → fresh); name taken ⇒
     recover once; codex update screen ⇒ `AgentUpdatePrompt`; other errors close the pane.
  6. `keymap.record` → new gen; `live.insert`; start the bridge if attached.
  - `HERDR_BIN_PATH` is **not** set by Keitora: herdr sets it in panes itself. Core only reads
    it (`crates/keitora-core/src/deps/tier2.rs:297`).
  - `launch.path` only shapes `PATH`; herdr picks the binary from `--kind`.
- **Resume decision** (`resume.rs:258`, `ResumeStore::resolve`): `fresh` ⇒ clear row, Fresh;
  stored row for this cli with a usable id ⇒ Resume (Claude: transcript file exists; Codex:
  always; Antigravity: `brain/<id>/` exists); else registry id if usable and not cleared; else
  Continue if any transcript (Claude/Codex) else Fresh. Ids come from `pane list`'s
  `agent_session` (herdr's integration hook) via `observe` (194), fed by every pane list.
  Depends on `crate::transfer::{claude_projects_dir, encoded_cwd_dir_name,
  claude_session_file_exists, claude_project_has_sessions}` (`transfer.rs:2121-2171`).
- **`kill`** (2990): `gate.admit_session`; unless a newer gen is mapped, `recovery.cancel(key)`
  + `keymap.resolve_recovered`; then `close_session(key, gen)` (2261: gen-gated; drop writer,
  stop bridge, `pane close` (not-found = ok), unmap, remove from live).
- **`kill_live`** (3007): same but kills the gen mapped *now* (a racing resume's newer pane),
  and cancels recovery even with nothing live.
- **`set_terminated`** (3059): under the key's spawn lock, so it serialises with a resume
  (`resume_locked`, 1177, re-reads the flag under the same lock and returns `Terminated`).
- **`shutdown`** (3171): `supervisor.expect_stop()` (not a death) → `recovery.explicit_stop()`
  (nothing owed a resume) → `explicit_stop = true` → `floor.reset()` → stop all bridges →
  `supervisor.stop` = `herdr server stop` (`supervisor.rs:525`) → clear live set +
  `keymap.clear_for_shutdown()`. Every session dies with the server.
- **`restart`** (3191): idle-phase only (second click a no-op); `ops.rediscover()`; still
  missing ⇒ error at once; else `mark_owed` (1387: every remembered key not quit/terminated is
  owed a resume, gen bump) → `floor.reset()` → `recovery.user_restart(generation)`: the driver
  runs `supervisor.stop_and_wait` (`supervisor.rs:544`: `server stop`, wait, **kill by pid**
  — our child's, else whatever `server_instance()` answers — wait again) → start → reconcile →
  resume each owed key via `resume_session` (1374 → 1166) using the `LaunchResolver`.
- **Boot resume** (`start`, 2545; `boot`, ~2010; `boot.rs`; `reconcile.rs`): adopt a running
  server of the same lineage (re-map panes by cwd), else hand it to recovery, which resumes
  owed sessions through the same `resume_session` path.

### 1.4 Terminate vs restart vs shutdown vs daemon restart

| Action | Persisted flag | Kills | Recovery | Server |
|---|---|---|---|---|
| Restart session (pane) | — | `kill(key, held gen)` | cancels key | stays |
| Launch with `fresh` | clears resume row | replaces pane | — | stays |
| Terminate | `terminated = true` **before** kill | `kill_live` (newest gen) | key dropped, never resumed | stays |
| Launch (after terminate) | `terminated = false` first | — | — | stays |
| Stop all / `daemon_shutdown` / quit-stop | explicit-Stop (memory) | every pane, via `server stop` | stands down, nothing owed | **stopped** |
| `daemon_restart` | — | every pane | every non-terminated key owed a resume | stop+kill, start, reconcile, resume |

### 1.5 SessionEngine (`src-tauri/src/engine/mod.rs`)

Not lifecycle-owning: derives idle/busy/waiting per worktree from `agent list` + hook rows,
publishes `status.db`. Lifecycle touches it only through `engine.note_launch` /
`note_launch_failed` (`mod.rs:980-987`) and the quit-prompt count (`host.rs:1935`). The GPUI
real backend already reads sessions from hook-written state; the engine is not needed for
launch/terminate/stop.

## 2. What keitora-core has, and what could move

### 2.1 Already in `crates/keitora-core/src`

- `session.rs`: `SessionKey` (+ reserved agent-update key), CPU arithmetic.
- `server.rs`: `ServerInstance` (+ `same_process`), `Generation`, `ServerStartHow`,
  `DeathEvent`, `ReconcileOutcome`, `ServerStatus`. Values only.
- `recovery/machine.rs`, `recovery/payload.rs`: the pure `RecoveryMachine` (events in,
  `Command`s out; `ResumeMode`, `QueueEntry`, …) and the `daemon://recovery` payload. Its
  driver/executor stay in `src-tauri/src/backend/herdr/recovery/driver.rs` (1061 lines).
- `procs.rs`: `hide_window`, `cmd_of`. `emit.rs`: `EmitSink`. `headroom.rs`,
  `herdr_bundle.rs` (the keitora-herdr build gate, used by `gpui/terminal/src/managed.rs`).
- `providers.rs`, `agent_updates/`, `deps/`, `projects/`, `diff/`, `activity/`, `perf/`.

### 2.2 Tauri-free pieces that could move cheaply (pure, ≤ ~1k lines with tests)

| Piece | Today | Deps to cut |
|---|---|---|
| `AgentLaunch`, `LaunchPolicy` | `backend/mod.rs:298-320` | none |
| `agent_launch_with_discovery`, `launch_for` | `host.rs:1301`, `1346` | `keitora_tasks` only; `discover` already injected |
| `worktree_listed` (+ `worktree_exists`) | `host.rs:1375-1408` | `keitora_tasks` only; must read the backend's registry file, not the process-wide one (backend-real's `clippy.toml` ban) |
| `terminate_session` / `launch_session` ordering | `host.rs:1771`, `1830` | generic over a 2-method trait (`set_terminated`, `kill_live`) |
| `agent.rs` (args, fallback, names, kind, update-screen text) | 751 lines | `SessionKey`, `ResumeDecision`, `HerdrError` code checks |
| `ResumeDecision` + `ResumeStore` | `resume.rs` (1044) | `PaneInfo` (observe), `crate::transfer` 4 small fns (`transfer.rs:2121-2171`) — move those too or inject via `ResolveCtx` |
| `pane_env_with` / `pane_path_with` / `prepend_dirs_to_path` / `pane_xdg_env` | `env.rs:728-915` | `OriginalXdg`, `keitora_tasks::windows_keitora_bin_dir` |

### 2.3 Tied to `PtyBackend` / `HerdrBackend` (do not port for this slice)

- `HerdrOps` (`ops.rs:154-223`) and the `real.rs` CLI client — duplicates
  `gpui/terminal/src/herdr.rs` with a different, unguarded surface (`server stop`, `--env`,
  `agent start`).
- `Supervisor` (`supervisor.rs`): spawns/stops the *Tauri-home* stock herdr; `stop_and_wait`
  kills by pid whatever answers the socket.
- `keymap.rs` (1976), `reconcile.rs`, `boot.rs`, `status_loop.rs`, bridges/writers, the
  recovery driver, `strict.rs` (transfer launch), `exe_missing`, `watchdog`.
- `hooks.rs::launch_prep_for_session` (2678 lines + `codex_hooks`, `antigravity_hooks`,
  `antigravity_trust`, `global_writes`, `codex_env` ≈ 4.8k): Tauri-free (one doc mention) but
  writes worktree files and, for Antigravity, global user config. Needed for hook-written
  session state, so it must come along eventually — see risks.

## 3. Tests worth porting

### 3.1 Host orchestration (`host.rs`, `mod tests`) — port nearly verbatim

- `terminate_sets_the_flag_before_killing_the_given_generation` (2705): flag then kill, in order.
- `terminate_without_a_generation_resolves_it_from_the_cached_sessions` (2725).
- `terminate_of_a_session_that_is_not_live_skips_the_kill` (2733).
- `terminate_during_recovery_still_sets_the_flag_and_succeeds` (2748).
- `a_terminate_that_cannot_persist_kills_nothing` (2773).
- `launch_clears_the_flag_and_then_spawns` (2784); `a_launch_that_cannot_clear_the_flag_does_not_spawn` (2811).
- `host_sessions_read_terminate_flags_per_project` (2851).
- `the_launch_resolver_finds_any_registered_project` (2956);
  `the_launch_resolver_keys_by_resolved_name_and_knows_its_limits` (2973).
- `agent_launch_with_discovery_*` (4024-4089): configured path kept; Codex/agy use discovery
  when unconfigured, bare name when not found; Claude never discovered; agy resume target is
  the conversation id.
- `spawn_pty_transfer_*` (3907-4002), `the_reserved_key_never_spawns_an_agent` (3983).
- `prevents_close_when_live_sessions_and_not_quitting` (3130) and siblings (3136-3168),
  `quit_prompt_counts_panes_until_ready_then_agents_only` (3245).

### 3.2 Backend semantics (`mod.rs` tests, over `herdr/fake.rs`) — port as behaviours

- Kill / generation: `kill_cancels_the_sessions_recovery` (3855),
  `kill_cancels_recovery_without_a_pane_and_while_recovering` (3878),
  `kill_removes_the_key_from_should_be_running` (3941),
  `a_late_kill_of_a_replaced_session_leaves_the_new_one_running` (7800),
  `jobs_queued_before_a_kill_never_reach_the_respawned_session` (5266).
- Terminate races: `set_terminated_waits_for_the_keys_spawn_lock` (6072),
  `terminate_after_a_racing_resume_kills_the_session_it_started` (6107),
  `terminate_with_nothing_live_still_cancels_the_keys_recovery` (6136),
  `a_resume_for_a_session_the_user_restarted_keeps_the_users_pane` (3907).
- Launch: `spawn_agent_resumes_with_flags` (7763),
  `spawn_agent_early_exit_falls_back_resume_continue_fresh` (7831),
  `spawn_agent_lost_name_falls_back_once` (7884), `spawn_agent_timeout_is_not_retried` (8221),
  `spawn_agent_fresh_clears_store_and_removes_from_should_be_running` (8894),
  `an_unmapped_orphan_holding_the_name_is_evicted_before_launch` (7965),
  `spawned_panes_get_the_users_xdg_env` (6233),
  `spawn_agent_with_the_server_down_reports_a_death_instead_of_starting_it` (6287),
  `server_not_started_by_spawn_while_gate_refuses` (6160),
  `spawn_before_the_boot_is_ready_is_not_connected` (6203).
- Shutdown / restart: `shutdown_clears_should_be_running` (5464), `shutdown_is_not_a_death`
  (5706), `shutdown_tells_the_controller_to_stand_down` (7643),
  `shutdown_and_restart_reset_a_stale_protocol_mismatch` (5889),
  `restart_stops_starts_reconciles_and_resumes_each_session_in_order` (6585),
  `a_second_restart_during_a_run_is_a_no_op` (6656),
  `restart_while_herdr_is_still_missing_fails_at_once_and_never_restarts` (6940),
  `the_resume_uses_the_launch_settings_current_at_resume_time` (6782).
- Pure units: `agent.rs` tests 212-747 (`build_agent_args_matrix`, `next_fallback_*`,
  `unsafe_resume_id_degrades_to_continue`, `agent_name_is_stable_unique_and_valid`, …);
  `resume.rs` tests 502-1035 (`resolve_*`, `terminated_flag_round_trips_and_feeds_skip_resume`,
  `set_terminated_without_a_db_is_an_error`, `degraded_store_still_resolves_from_transcripts`).

### 3.3 "Never stop a server we don't own"

- The Tauri backend has **no** ownership check on stop: isolation is by environment (its own
  `XDG_*`/`HERDR_CONFIG_PATH` home, `env.rs:1-21`), and `stop_and_wait` kills whatever pid
  answers (`supervisor.rs:544`; test `stop_and_wait_kills_a_server_that_refuses_by_pid_then_gives_up`,
  `supervisor.rs:1011`, asserts it kills the *adopted* server's pid). Also
  `a_start_after_a_false_death_stops_the_live_server_first` (`mod.rs:7464`). Do **not** port
  these as a model for GPUI.
- The guards to keep and extend are GPUI's own:
  - `gpui/terminal/src/managed.rs:795` `something_else_on_the_socket_is_never_stopped`
    (a stock herdr image on the socket ⇒ `NotOurs`, zero ops); `:771`, `:780`, `:829`, `:844`.
  - `gpui/terminal/src/allow.rs` `every_other_shape_is_refused` (~420: `server stop`, `session
    list`, … refused) and the ownership check (`OwnedPanes`): a pane id is usable only if this
    process created it.
  - `gpui/backend-real/src/real_tests.rs:323` `refuses_server_actions` (`daemon_restart`,
    `stop_all_sessions` ⇒ `Unavailable("no private herdr server…")`, no daemon events) and
    `skeleton_surfaces_answer_empty_or_unavailable` (93). These flip when the slice lands; the
    replacement tests must prove the action reaches only the managed home.
- GPUI contract/mock expectations to match: `gpui/backend/src/mock_tests.rs`
  `terminate_then_launch_round_trips_a_session` (472),
  `launching_a_terminated_worktree_creates_its_session` (518),
  `restart_bumps_the_generation_and_clears_worktree_health` (530),
  `session_actions_check_their_target` (549),
  `restarting_a_connected_daemon_takes_its_sessions_down_and_back` (711),
  `stopping_all_sessions_takes_every_project_offline` (799). Mock: restart of a terminated
  worktree is `Invalid` ("launch it instead", `mock.rs:1153`).

## 4. Recommended minimal path

The GPUI `Backend` seam already has the shape (`gpui/backend/src/backend.rs:287-299`):
`session_terminate(project, worktree)` (no gen), `session_launch(.., fresh) -> u64`,
`session_restart(.., fresh) -> u64`, `daemon_restart()`, `stop_all_sessions()`. Real backend
stubs: `gpui/backend-real/src/real.rs:776-808` (`not_yet` / `no_private_server`). There is no
separate `daemon_shutdown` on the seam: `stop_all_sessions` is it (as in Tauri).

### Step 1 — core `launch` module (move, with tests)

`crates/keitora-core/src/launch/`: `AgentLaunch`/`LaunchPolicy`,
`agent_launch_with_discovery` + `launch_for` (taking a `&UserConfig` the caller loaded from its
own registry file), `worktree_listed`, `agent.rs`'s pure parts, `ResumeDecision`, and the pane
`PATH`/XDG builders. Re-export from `src-tauri` so the Tauri app keeps its call sites (same
pattern as `recovery`: `pub use keitora_core::recovery::{machine, payload}`,
`recovery/mod.rs:12`). Port the §3.1 launch-resolver and `agent_launch_with_discovery_*`
tests and the `agent.rs` unit tests with it.

### Step 2 — core `lifecycle` ordering (move, with tests)

A small trait `SessionControl { set_terminated; kill_live; spawn_agent }` and the two
orderings `terminate_session` / `launch_session` from `host.rs:1771/1830`, so both hosts share
"persist first, then kill" and "clear first, then spawn". Port the five terminate/launch
tests (2705-2811) against a recording fake.

### Step 3 — resume store in core

Move `ResumeStore` (terminate flags + resume rows on `keitora_tasks::LocalStore`) with the
four `transfer` helpers. The GPUI store must live in the **managed home**
(`<data dir>\herdr\resume.db`), never `<KEITORA_HOME>/herdr/resume.db` — sharing the Tauri
file would let one app's terminate flag or fresh-clear leak into the other's sessions.

### Step 4 — GPUI driver in `gpui/backend-real` (new, not a port)

- Ops seam: extend `gpui/terminal`'s client with exactly the new shapes the lifecycle needs —
  `workspace create --cwd C --env K=V…` (or rely on the fork's `KEITORA_PANE_XDG_*` carriers
  for XDG and pass only PATH/marker env), `agent start <name> --kind <k> --pane <p> --timeout
  <ms> -- args…`, `agent list` — each allow-listed in `allow.rs`, with `pane close` still
  limited to owned panes. Ownership of agent panes must survive an app restart (the managed
  server outlives the app), so `OwnedPanes` needs a persisted key→pane ledger, analogous to
  the Tauri `keymap` but much smaller.
- Launch / restart: resolve `(cwd, AgentLaunch)` via core `launch_for`; refuse a terminated
  key; per-key lock; `ResumeStore::resolve`; build args; create pane; `agent start`; fallback
  chain on early exit; gen = monotonic per key. `session_restart` = kill the held gen + launch
  (as the pane does), refusing a terminated key like the mock. `fresh` clears the resume row.
- Terminate: core `terminate_session` over the GPUI driver (flag under the key's lock, then
  close the newest owned pane).
- Stop all: stop the **managed** server through `managed.rs`'s "ours" check (image = bundled
  exe) — a `stop_ours`-style call, not `stop_for_update`'s update wording, and never the
  Tauri home's `herdr server stop`. Then mark every session offline, clear the ledger, and
  emit `SessionsChanged` + `DaemonStatus`. Keep the "nothing owed a resume" semantic.
- `daemon_restart`: stop-ours + `managed::ensure`, then resume every non-terminated key from
  the ledger through the same launch path (a minimal sequential resume; the full
  `RecoveryMachine` driver is a later slice).
- Resume on boot: after `ensure` returns `Adopted`, re-map ledger keys to live panes by
  pane id/cwd (`pane list`); on `Started`/`Replaced`, resume non-terminated keys (respect the
  `Replaced` notice: "sessions restarted").
- Hooks: launches need `launch_prep` for hook-written session state. Either move
  `hooks.rs` + siblings to core behind a "writes allowed under these roots" guard, or (first
  slice) inject a prep function that is a no-op in sandbox runs and say so in the UI.

### Risks

1. **Stopping the wrong server.** The user runs a real Keitora (Tauri, stock herdr,
   `<KEITORA_HOME>/herdr`) alongside dev builds. Reusing `HerdrBackend`/`Supervisor` with an
   env that resolves to that home would adopt it and `server stop`/kill-by-pid it on
   stop-all or restart. Only the GPUI managed home, image-checked, may ever be stopped; keep
   `refuses_server_actions`-style tests that prove a foreign server on the socket is left
   alone (and `NotOurs` with zero ops), and that the Tauri home path is unreachable from
   backend-real.
2. **Shared server, shared panes.** The managed server also hosts the GPUI terminal panes
   (scratch source today). Stop-all kills all of them; restart replaces them. The terminal
   layer must treat it as a server stop, not a crash (Tauri: `expect_stop`,
   `shutdown_is_not_a_death`).
3. **Hooks write outside the sandbox.** `prepare_worktree` writes `.claude`/`.codex` files in
   worktrees and Antigravity's global hooks. In a sandbox home that must be confined to the
   sandbox's worktrees and never reach the user's global agent config (cf. the live-config
   clobber incident). Gate it with the sandbox guard before any launch runs.
4. **Fork parity.** keitora-herdr must support `agent start`, `--env` on `workspace create`,
   `agent list` and the integration install (resume ids come from herdr's hook via `pane
   list`'s `agent_session`). Verify in an isolated home before relying on it.
5. **Resume store split.** Two apps, two `resume.db`s: a session terminated in one app is not
   terminated in the other. Acceptable while GPUI is opt-in, but document it.
6. **Scope creep.** `HerdrBackend` is ~30k lines with its siblings; porting it wholesale
   drags the engine, transfer, recovery driver and bridges. Keep the GPUI driver minimal and
   grow it slice by slice (full recovery machine, transfer-strict launch, codex update prompt,
   name-taken recovery later).
7. **Process-wide registry reads.** `launch_for`/`worktree_exists` call
   `UserConfig::load()`; backend-real bans that (`clippy.toml`). The moved functions must take
   the loaded config, not load it.
