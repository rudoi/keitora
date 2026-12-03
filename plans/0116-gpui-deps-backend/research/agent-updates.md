# Research: moving agent CLI update tracking into `keitora-core`

Read-only survey of `src-tauri/src/agent_updates/` (mod.rs 1664 lines, model.rs 1656,
probe.rs 323, commands.rs 175) against `crates/keitora-core` and the GPUI side. Line
numbers are as of `4f428843`.

Split used throughout:

- **Tracking half (this slice):** probing, the snapshot/assessment, `check(force)` + its
  30 s coalesce, `skip`, `agent-updates://status`, the check schedule, and `restart` (it
  only emits `agent-updates://restart` with keys).
- **Run half (later slice):** `agent_update_run` (`start_run` + `spawn_watcher`),
  `agent_update_close`, `agent_update_live_sessions`, `agent_update_stop`.

## 0. TL;DR

- `model.rs` is pure apart from three trivially replaceable imports. Move it **whole**,
  including the run-only rules (shell quoting, sentinel, outcome), because the snapshot's
  `AgentUpdateEntry.run: Option<UpdateCommand>` is computed during a *check*.
- `AgentUpdates` (mod.rs:206-596) is already Tauri-free. It is built over `Prober` and
  `EmitSink`. Its only src-tauri ties are `PtyBackend` in `start_run` (386-430) and
  `SessionKey`, which is already `keitora_core::session::SessionKey`. The seam falls
  **inside** this struct: `start_run`/`pane_shell_family` use a herdr pane, and nothing
  else does.
- The real `MachineProber` (probe.rs:89-190) is the hard part. It depends on
  `codex_env` (version probing + caches), `transfer::codex_command`,
  `backend::herdr::configure_command`, the updater's reqwest client, and three
  live-path resolvers (`UserConfig::load`, `resolve_active`, `dirs::home_dir`).
- `deps` (doctor) reuses `Prober` + `MachineProber` + `model::install_hint`. Any core
  move of `deps` therefore depends on this one. Do this slice first or together with it.
- The GPUI model types match the Tauri wire types field for field (§6). A
  `map_one` serde round-trip works with no changes.

## 1. Dependencies on the rest of src-tauri / keitora-tasks

### 1a. Tracking half

| Where | Dependency | Core equivalent / seam |
|---|---|---|
| mod.rs:24 | `crate::activity::lock` | Already `keitora_core::locks::lock` (re-exported at src-tauri activity/mod.rs:24, lib.rs:34). |
| mod.rs:26 | `crate::backend::EmitSink` | `keitora_core::EmitSink` (src-tauri backend/emit.rs:5 re-exports it). |
| mod.rs:26 | `SessionKey` (in `UpdateSession::from`, `stop`, `restart`) | `keitora_core::session::SessionKey`, which has `agent_update()` and `is_reserved()` (session.rs:20, 30). |
| mod.rs:20 | `keitora_tasks::{CliKind, UpdatesConfig, UserConfig}` | Core already depends on keitora-tasks. `UpdatesConfig::{skipped, skipped_mut, agent_check_hours, DEFAULT_AGENT_CHECK_HOURS}` is at config.rs:436-480. |
| model.rs:10, used at 203 | `crate::backend::herdr::agent::herdr_kind` | It is just `cli.spec().herdr_kind` (agent.rs:19-21). Inline it in core. |
| model.rs:11 | `crate::backend::SessionKey` (`sessions_of`, 625-633) | Core `SessionKey`. |
| model.rs:434 | `crate::codex_env::starts_with_semver` | A pure fn (codex_env.rs:204-214). Move it to core and re-export it from codex_env. |
| model.rs (deps) | `semver`, `chrono`, `serde_json` | Core has chrono/serde_json. **Add `semver = "1"`** to keitora-core. |
| mod.rs:29, probe.rs | `Prober` / `MachineProber` | `Prober` (probe.rs:23-40) is pure. Move it. For `MachineProber`, see §3 and §8. |
| mod.rs:661-669 `startup` | `tauri::{AppHandle, Manager}`, `dirs::home_dir()`, `crate::backend::AppSink` | Stays in src-tauri as glue. Core takes `home: Option<String>` (it already does: `AgentUpdates::new(prober, sink, home)` at 223). |
| mod.rs:672-680 `recovery_settled` | `SharedBackend::recovery_snapshot()` + `crate::backend::herdr::recovery::Phase` | `Phase` is `keitora_core::recovery::machine::Phase`. The backend handle is the seam: pass `settled: &dyn Fn() -> bool`. |
| mod.rs:684-710 `spawn_schedule` | `AppHandle` / `app.state::<AgentUpdates>()`, `UserConfig::load()` at 698 (live) | Core `run_schedule(updates, settled, sleep)` reads the hours through `prober.config()` (§8). The thread spawn stays with the host. |
| commands.rs:32-69 | `tauri::{State, AppHandle}`, `keitora_tasks::user_config_path()` at 61 (live) | The commands stay. Core gets `skip_at(registry: &Path, cli, version)` (§3). |
| commands.rs:143-155 `agent_update_restart` | `live_sessions(&engine(&app), cli)`, i.e. `SharedEngine` + `crate::host::launch_for` | Core `restart(cli, live: &[SessionKey])` already takes the keys. The host computes `live`. |

### 1b. Run half (stays in src-tauri this slice)

| Where | Dependency | Notes |
|---|---|---|
| mod.rs:386-430 `start_run` | `&dyn PtyBackend`: `kill_live`, `spawn`, `run_line`, `kill` (backend/mod.rs:496, 620, 629, 672) | Also reads private parts of `AgentUpdates`: `run_lock`, `is_current` (432), `abandon` (535), and `RunTicket.command`. |
| mod.rs:600-625 `pane_shell_family` | `PtyBackend::pane_shell` (backend/mod.rs:600) | Its logic is pure apart from the one backend call. |
| mod.rs:630-637 `live_sessions` | `engine::SessionEngine::running_keys_or_all_live` (engine/mod.rs:863), `UserConfig::load()` (live, 632), `crate::host::launch_for` (host.rs:1358) | Used by **restart** (tracking) and by stop/live_sessions (run). |
| mod.rs:640-657 `spawn_watcher` | `AppHandle`, `SharedBackend::read_history` (backend/mod.rs:591), `SessionKey::agent_update()` | Threads plus a backend read. |
| commands.rs:78-153 | `crate::backend::{SessionKey, SharedBackend}`, `crate::engine::SharedEngine`, `tauri::async_runtime::spawn_blocking` | — |
| mod.rs:715-716 (tests) | `crate::backend::fake::{Call, FakeBackend}`, `PtyBackendError` | The run-half tests are bound to src-tauri's fake backend. |

Pane-free parts of the run state that can move with the struct: `begin_run` (354),
`wait_unless_superseded` (437), `watch` (449; history arrives through a closure),
`finish_run` (491), `close` (526), `end_run` (542), `stop` (551), `run_gen`/`Condvar`.

No `crate::paths` use anywhere in agent_updates. (`deps/mod.rs:205` uses
`paths::keitora_home`, but that's deps' own.)

## 2. Events

Constants are at mod.rs:31-34. They're all emitted through `self.emit` (240-245):
`serde_json::to_value(payload)` then `sink.emit(event, value)`. This is already the
`EmitSink` shape, so nothing changes.

| Event | Payload | Emitted by | Half | GPUI `Event` |
|---|---|---|---|---|
| `agent-updates://status` | `AgentUpdatesSnapshot` (125-134) | `update()` (248-256): every `check` (324), `skip_changed` (338), `begin_run` (367), `finish_run` (514), `end_run` (545), `stop` (560), `restart` (574), watch timeout (486) | tracking (also fired by run steps) | `Event::AgentUpdatesStatus(AgentUpdatesSnapshot)` (gpui/backend/src/backend.rs:118) |
| `agent-updates://run` | `RunEvent {cli, outcome: RunOutcome}` (183-187) | `watch` timeout (479), `finish_run` (505) | run | `Event::AgentUpdateRun(AgentRunEvent)` (backend.rs:120) |
| `agent-updates://stop` | `SessionsEvent {cli, keys: Vec<UpdateSession>}` (190-194) | `stop` (553) | run | **none** |
| `agent-updates://restart` | `SessionsEvent` | `restart` (587) | tracking | **none**: GPUI has no restart event. Its trait only returns the keys (backend.rs:381-384). |
| `agent-updates://prompt` | `{project, worktree, cli}` | **not this module**: `backend/herdr/mod.rs:120`, emitted at 1061 on launch | n/a | none |

Notes:
- `check` emits status **once** per probing check. A coalesced check emits nothing
  (test at mod.rs:886-887).
- `restart` emits status (the stopped list is cleared) and then `restart`.
- GPUI mapping: add arms to `impl EmitSink for State` (gpui/backend-real/src/real.rs:237).
  `STATUS_EVENT` maps to `Event::AgentUpdatesStatus(serde_json::from_value(payload))`
  and `RUN_EVENT` to `Event::AgentUpdateRun(...)`. Drop stop/restart, or add a variant
  if GPUI panes ever restart. Note that this sink currently **ignores the payload** and
  re-reads (it was written for registry events). Agent events carry the whole state, so
  use the payload. Export the event-name constants from core so both hosts match on the
  same `&str`.

## 3. Process / IO side effects

All of these are behind `Prober` (probe.rs:23-40). The `AgentUpdates` logic never does IO
directly.

| `Prober` method | Real implementation (probe.rs) | Side effect |
|---|---|---|
| `config()` | 125-127: `UserConfig::load().unwrap_or_default()` | **Live registry** through `user_config_path()` (`KEITORA_CONFIG_HOME` or `dirs::config_dir()`). |
| `exe(cli, cfg)` | 129-134: `keitora_tasks::resolve_active()` (**live**: env `KEITORA_PROJECT`, then the active project, then registry match with a cwd/git fallback), then `resolve_provider_path`, then `discover_cli_cached(cli)` | Discovery may run the login shell (unix) and reads PATH / known install dirs under `dirs::home_dir()` (inside keitora-tasks config.rs:2895+). |
| `resolve(exe)` | 136-142: `std::fs::canonicalize` + `strip_extended_prefix_str` | fs read |
| `is_file(path)` | 144-146 | fs stat (npm candidates beside the install) |
| `installed(cli, exe)` | 148-167: `<exe> --version` via `codex_env::{codex_version, cached_version_with, probe_cli_version}` with PATH set to `probe_path` (99-102: the exe's dir + `base_spawn_path`, which on unix is `keitora_tasks::unix_spawn_path()`, a login-shell PATH) | **Spawns the CLI.** Bounded to 5 s (codex_env.rs:266-306), `CREATE_NO_WINDOW` via `backend::herdr::configure_command` (herdr/mod.rs:200). On Windows it goes through `cmd /C <short_path>` via `transfer::codex_command` (transfer.rs:3150-3162). Results are cached per exe in process statics: `CODEX_VERSION_CACHE` (codex_env.rs:220, **shared with transfer.rs:814**), `CLAUDE_VERSION_CACHE` / `AGY_VERSION_CACHE` (probe.rs:92, 95). A miss is cached for `DISCOVER_NONE_TTL` (30 s). |
| `invalidate(cli, exe)` | 169-179 | Clears those caches (run half: `finish_run`). |
| `latest(cli)` | 181-189: `latest_with(cli, version_json, Utc::now(), &npm_fetch)` | Codex: reads `$CODEX_HOME/version.json` or `~/.codex/version.json` (`std::env::var("CODEX_HOME")` + `dirs::home_dir()`, using `codex_env::codex_home_dir` at codex_env.rs:155) and trusts it if it is under 24 h old. Otherwise it does a **network GET**. |

Network (probe.rs:15-20, 106-122):
- Claude: `https://registry.npmjs.org/@anthropic-ai/claude-code/latest`, parsed by
  `model::parse_npm_latest`.
- Codex: `https://registry.npmjs.org/@openai/codex/latest`, used only when version.json
  is stale or missing.
- Antigravity: `<AGY_MANIFEST_BASE>/<platform>.json` (a run.app manifest host;
  `manifest_platform_key` at 44-54), parsed by `parse_manifest_latest`.
- Client: `crate::updater::source::http_client()` (updater/source.rs:80-96), a shared
  `reqwest::blocking::Client` with UA `Keitora/<ver>`. It installs the rustls `ring`
  provider. There's a per-request 10 s timeout and an `Accept: application/json` header.
  No user data is sent. **keitora-core has no HTTP dependency.**

Injectable seams that exist today:
- `Prober` trait. Tests use `FakeProber` (mod.rs:720-773). deps tests use their own
  (deps/service_tests.rs:329-351).
- `latest_with(cli, version_json: FnOnce, now, fetch: &dyn Fn(&str)->Option<String>)`
  (probe.rs:65-86). Network and clock are injected. All 6 probe.rs tests use it.
- `cached_version_with(cache, exe, path, now, probe)` (codex_env.rs:225), with the
  probe injected.
- `EmitSink`.
- `home: Option<String>` given to `AgentUpdates::new`. It is used by `install_kind` and
  as the run cwd. `startup` fills it from `dirs::home_dir()` (mod.rs:662).

Update execution: **none in the tracking half.** The only execution is typing the line
into the herdr pane (`start_run`, run half).

Every default/live path resolution in the module:
1. probe.rs:126: `UserConfig::load()` (`Prober::config`)
2. probe.rs:130: `keitora_tasks::resolve_active()` (`Prober::exe`)
3. probe.rs:131-133: `discover_cli_cached` (machine discovery, uses `dirs::home_dir` internally)
4. probe.rs:184-186: `CODEX_HOME` env + `dirs::home_dir()` (version.json)
5. probe.rs:100 to codex_env.rs:129-141: `unix_spawn_path()` / process `PATH`
6. mod.rs:632: `UserConfig::load()` (`live_sessions`; restart + run half)
7. mod.rs:662: `dirs::home_dir()` (`startup`)
8. mod.rs:698: `UserConfig::load()` (schedule interval)
9. commands.rs:61: `keitora_tasks::user_config_path()` (`agent_update_skip`)

Items 1, 2, 6, 7, 8 and 9 are on gpui/backend-real/clippy.toml's `disallowed-methods`
list (`UserConfig::load`, `user_config_path`, `resolve_active`, `dirs::home_dir`). The
lint only checks direct calls in backend-real, so core must expose explicit-path forms
and backend-real must use those.

## 4. Relation to `deps/` and `available_providers`

**deps reuses this module's probing; it has no probe of its own for CLIs:**
- deps/service.rs:12 `use crate::agent_updates::probe::Prober;` and 168-169:
  `DepsContext.prober: Box<dyn Prober>` ("Finds claude/codex for the doctor").
- deps/mod.rs:211 builds the context with `Box::new(crate::agent_updates::probe::MachineProber)`.
- deps/doctor.rs:127-158 `cli_row` uses `prober.exe`, `prober.installed` and
  `crate::agent_updates::model::install_hint` (142). doctor.rs:161-175 `rows` uses
  `prober.config()`.
- deps/service_tests.rs:22, 329-351 (`FakeProber`), 1524 (`install_hint`).
- So the doctor shares the version caches with update checks: a check warms the doctor's
  `--version`.
- Implication: if 0116 also moves `deps` into core, then `Prober`, `MachineProber` and
  `install_hint` must already be in core. Keep the src-tauri paths
  `crate::agent_updates::{probe::Prober, probe::MachineProber, model::install_hint}`
  as re-exports so deps compiles unchanged in the meantime.

**available_providers** (GPUI `Backend::available_providers -> ByCli<bool>`,
gpui/backend/src/backend.rs:216; real backend stub `not_yet` at
gpui/backend-real/src/real.rs:732; consumed as the `Providers` slot in
gpui/app/src/store.rs:115):
- The Tauri counterpart is **not** in agent_updates. It is the `cli_availability` command,
  host.rs:359-390 (frontend `cliAvailability()` at src/lib/ipc.ts:1744). It returns
  `BTreeMap<CliKind,bool>`: Claude is always `true`, otherwise
  `resolve_provider_path(cli, active project, user).is_some() || discover_cli_cached(cli).is_some()`
  (`discover_for_launch`, host.rs:1297-1307, returns `None` under `cfg(test)`). It uses
  live `UserConfig::load()` + `resolve_active()` (host.rs:361-362).
- `cli_availability_with` (host.rs:377-390) is pure, with discovery injected. It is a
  good candidate to move to core next to `Prober::exe`. It needs
  `(user, project, discovered)`, and GPUI supplies `UserConfig::load_from(home.registry)`
  + `active_config(&user)` (real.rs:391-394).
- Subtle difference to keep: `Prober::exe` drops a blank configured path
  (`.filter(|p| !p.trim().is_empty())`, probe.rs:132) and does not force Claude.
  `cli_availability` counts any configured path and forces Claude. Don't unify them
  silently.
- agent_switch.rs:174 and herdr/supervisor.rs:274 also call `discover_cli_cached`
  directly. That's unrelated to this move.

## 5. Public API used by the rest of src-tauri

- lib.rs:9: `mod agent_updates;` (private module, crate-visible).
- host.rs:2383: `crate::agent_updates::startup(app.handle().clone())` in setup, after the
  backend is managed and before `deps::startup` (2385). deps reads `SharedBackend` and
  `SharedEngine`, not `AgentUpdates`.
- host.rs:2528-2535: the 8 commands in `generate_handler!`:
  `commands::{agent_updates_status, agent_updates_check, agent_update_skip, agent_update_run, agent_update_close, agent_update_live_sessions, agent_update_stop, agent_update_restart}`.
- deps: `agent_updates::probe::{Prober, MachineProber}` and `agent_updates::model::install_hint` (§4).
- Managed state: `app.manage(AgentUpdates)` (mod.rs:663). It is read through
  `State<'_, AgentUpdates>` / `app.state::<AgentUpdates>()` in commands.rs (33, 44, 66,
  82, 98, 133, 152) and in mod.rs (645, 694, 702). A core type works as Tauri state
  unchanged (it's `Send + Sync + 'static`).
- Timers: `spawn_schedule` (mod.rs:684-710). It waits `FIRST_CHECK_DELAY` = 10 s, then
  polls recovery settle every 2 s, capped at 3 min. Then it calls `check(false)` and
  re-reads `agent_check_hours` every 60 s (`model::check_due`; 0 means start only). The
  watcher thread `agent-update-watch` is run half.
- Nothing outside agent_updates/host/deps touches it. The TS side only goes through
  commands and events.

A re-export shim that keeps everything compiling, in
`src-tauri/src/agent_updates/mod.rs` after the move:

```rust
pub mod commands;            // stays (Tauri)
pub mod probe { pub use keitora_core::agent_updates::probe::*; /* + MachineProber if it stays here */ }
pub mod model { pub use keitora_core::agent_updates::model::*; }
pub use keitora_core::agent_updates::{AgentUpdates, AgentUpdatesSnapshot, AgentUpdateEntry,
    UpdateSession, StoppedSession, RunPlan, RunTicket, RunEvent, SessionsEvent, WatchEnd,
    STATUS_EVENT, RUN_EVENT, STOP_EVENT, RESTART_EVENT};
// stays: startup, spawn_schedule glue, recovery_settled, live_sessions, spawn_watcher,
//        start_run/pane_shell_family (or the PtyBackend -> UpdatePane adapter)
```

## 6. GPUI model types vs the src-tauri serde types

`gpui/model/src/agent_updates.rs` against src-tauri:

| Type | Tauri | GPUI | Match |
|---|---|---|---|
| `InstallKind` | model.rs:20-27, `snake_case`, Npm/Brew/Native/Unknown | 14-21, the same | yes |
| `AgentUpdateState` | model.rs:30-50, `tag="type"`, `snake_case`; Unchecked, NotInstalled, Unknown, UpToDate, Available{installed,latest,command:Option}, Skipped{latest} | 24-40, the same | yes |
| `AgentUpdateEntry` | mod.rs:75-93: cli, state, installed, latest, exe, install_kind, command, `#[serde(skip)] run`, guidance | 43-56: the same minus `run` | yes (`run` is never on the wire) |
| `UpdateSession` | mod.rs:51-55 {project, worktree} | 75-79 | yes |
| `StoppedSession` | mod.rs:67-72 `#[serde(flatten)] session` + cli | 82-87, the same flatten | yes |
| `AgentUpdatesSnapshot` | mod.rs:125-134 {agents: BTreeMap<CliKind,_>, checked_at, stopped, running} | 90-99 | yes |
| `RunOutcome` | model.rs:53-71, `tag="type"`; Updated{from,to}, Unchanged{version}, Failed{code,hint}, TimedOut | 117-124 | yes |
| `RunEvent` / `AgentRunEvent` | mod.rs:183-187 {cli, outcome} | 127-131 | yes (name differs only) |
| `SessionsEvent` | mod.rs:190-194 {cli, keys} | absent | n/a (no GPUI event) |
| `RunPlan` | mod.rs:164-168 {command, cwd} | absent | run half |
| `CliKind` | keitora_tasks config.rs:93-102, `snake_case` (one-word variants, so the same as lowercase), `Ord` in Claude<Codex<Antigravity order | gpui/model/src/types.rs:15-21, `lowercase`, the same `Ord` | yes. BTreeMap map keys serialize as `"claude"` etc. on both sides. |

`Default` for the snapshot is equivalent on both sides (one `Unchecked` per `ALL` /
`CLI_KINDS`, which hold the same order). `ByCli<bool>` (gpui/model/src/providers.rs:13-18)
has no serde derive, so `available_providers` needs a hand conversion from
`BTreeMap<CliKind,bool>` (`ByCli::from_fn`), not `map_one`. Core types only need
`Serialize`. `map_one` (real.rs:366-371) round-trips into the model's `Deserialize`.

## 7. Test inventory

| File | Count | What | Live / network risk |
|---|---|---|---|
| model.rs | 34 (645-1651) | Pure: version parsing, install kind, npm candidates, update commands, assess, wire shape, shell rendering/quoting, sentinel, outcomes, watch delay, schedule, `sessions_of`, agy specifics, `install_hint` | None. Some assert `cfg!(windows)`-dependent output. `sessions_of` builds `SessionKey` (core). |
| probe.rs | 6 (192-323) | `latest_with` with injected fetch/clock, `manifest_platform_key`, agy manifest URL | None: fetch is a closure, never `npm_fetch`/`MachineProber`. `agy_latest_reads_the_manifest_only` branches on `manifest_url()` (real `consts::OS/ARCH`, no IO). |
| mod.rs | 32 (835-1663) | **Tracking (13):** `starts_unchecked`, `check_assesses_both_clis_and_emits_status`, `a_missing_cli_is_not_installed_and_never_fetched`, `unforced_checks_coalesce_until_one_completes_long_enough_ago`, `skipping_hides_until_a_newer_release`, `an_npm_install_updates_through_its_own_npm`, `a_linked_npm_install_without_its_npm_falls_back_to_path`, `stop_then_restart_round_trip`, `stopped_session_wire_shape_is_flat`, `snapshot_default_has_an_unchecked_entry_per_provider`, `check_probes_every_provider`, `skip_changed_uses_the_antigravity_skip`, `snapshot_wire_shape_is_keyed_by_provider`. **Run, pane-free (9):** `run_is_refused_without_a_command`, `run_plan_carries_the_display_command_and_home`, `watch_finishes_on_the_sentinel_and_reprobes`, `a_failed_run_reports_its_hint_and_keeps_the_banner`, `watch_times_out_and_close_cancels`, `a_newer_run_supersedes_the_old_watcher`, `watch_waits_back_off_and_stop_at_the_bound`, `close_and_a_newer_run_wake_a_waiting_watcher`, `a_current_run_waits_out_its_delay`. **Run, `FakeBackend` (10):** `start_run_*` (5), `a_pane_that_cannot_be_opened_ends_the_run`, `a_line_that_cannot_be_typed_ends_the_run`, `an_unknown_shell_is_refused_and_its_pane_closed`, `close_waits_for_a_start_in_progress`, `a_refused_run_opens_no_pane` | None: `FakeProber` + `Recorder`, home `/Users/me` or `/home/u`. Timing-sensitive: `close_and_a_newer_run_wake_a_waiting_watcher` (20 ms sleep vs a 15 s bound), `a_current_run_waits_out_its_delay` (30 ms). One test calls the private `is_current` (mod.rs:1545). |
| commands.rs | 1 (157-175) | `agent_update_skip_persists_antigravity`: `set_skipped` + `save_to`/`load_from` in a `tempfile` dir | None (explicit path). |
| deps/service_tests.rs | uses `Prober` | Own `FakeProber` | None |

Nothing in the tests calls `MachineProber`, `npm_fetch`, `UserConfig::load`,
`user_config_path` or `startup`. src-tauri dev-deps enable `live-path-guard`
(Cargo.toml:85), and core's dev-deps do too, so an accidental live resolution in a moved
test would abort. **Gap:** `MachineProber` itself has no tests. Any refactor that
parameterises it (paths, fetch) needs new tests with fake fetch, temp registry and fake
version probe.

## 8. Recommended move plan

### What moves to `crates/keitora-core/src/agent_updates/`

1. **`model.rs`**, all of it, with its 34 tests. Make three changes: `herdr_kind(cli)`
   becomes `cli.spec().herdr_kind`; `crate::codex_env::starts_with_semver` becomes a core
   fn; `SessionKey` comes from `crate::session`. Add `semver = "1"` to core's Cargo.toml.
2. **`mod.rs` state**: `AgentUpdates` and all its types/constants (31-596 minus
   `start_run`), with the 13 tracking tests and the 9 pane-free run tests (they only need
   `FakeProber` + `Recorder`, both portable). `begin_run`, `watch`, `finish_run`,
   `close`, `stop` and `restart` are pane-free, so moving them keeps one owner of the
   snapshot's `running`/`stopped` fields.
3. **New core API for the GPUI host's explicit paths**:
   ```rust
   impl AgentUpdates {
       /// Persist `version` as skipped in `[updates] agent_skip_<cli>` of the registry at
       /// `registry`, then re-assess (emits status).
       pub fn skip_at(&self, registry: &Path, cli: CliKind, version: String)
           -> Result<AgentUpdatesSnapshot, String>;   // modify_at + skip_changed
       pub fn check_hours(&self) -> u32;               // prober.config().updates.agent_check_hours()
   }
   /// The check schedule's loop body (never returns); the host owns the thread.
   pub fn run_schedule(updates: &AgentUpdates, settled: &dyn Fn() -> bool,
                       sleep: &dyn Fn(Duration));
   ```
   Tauri's `agent_update_skip` calls `skip_at(&user_config_path()?, ...)`, so behaviour is
   identical. The schedule keeps `FIRST_CHECK_DELAY`/`SETTLE_*`/`SCHEDULE_TICK`.
   Replacing `UserConfig::load().map(..).unwrap_or(DEFAULT)` with
   `prober.config().updates.agent_check_hours()` is equivalent, because a default
   `UpdatesConfig` yields `DEFAULT_AGENT_CHECK_HOURS`.
4. **`probe.rs` pure part**: `Prober`, the URL constants, `manifest_platform_key`,
   `manifest_url`, `latest_with` and their 6 tests.
5. **`MachineProber`, made host-neutral** (recommended in this slice, because GPUI needs a
   real prober and deps-in-core needs it too):
   ```rust
   pub type Fetch = Arc<dyn Fn(&str) -> Option<String> + Send + Sync>;
   pub enum ProberConfig {
       /// The process registry + `resolve_active()` (the Tauri app; disallowed in backend-real).
       Process,
       /// An explicit registry; the project is its active entry (`effective_config`).
       Registry(PathBuf),
   }
   pub struct MachineProber { config: ProberConfig, fetch: Fetch, home: Option<PathBuf> }
   ```
   - `config()`: `Process` calls `UserConfig::load()`; `Registry(p)` calls `UserConfig::load_from(p)`.
   - `exe()`: `Process` calls `resolve_active()`; `Registry` calls
     `user.active_project()` then `effective_config` (same as backend-real
     `active_config`, real.rs:391; consider moving that helper to core), then
     `resolve_provider_path` and `discover_cli_cached`.
   - `latest()`: `version_json` uses the injected `home` instead of `dirs::home_dir()`
     (`CODEX_HOME` env is still honoured). Network goes through `fetch`.
   - `installed`/`invalidate`: move the version-probe pieces of `codex_env` into core
     (e.g. `keitora_core::agent_updates::version`): `VersionCache`,
     `cached_version_with`, `invalidate_version`, `probe_cli_version`,
     `codex_version`/`invalidate_codex_version` + `CODEX_VERSION_CACHE`,
     `parse_codex_version_output`, `starts_with_semver`, `base_spawn_path`,
     `path_for_exe`, `compose_path`, `codex_home_dir`. Inline a Windows
     `cmd /C keitora_tasks::short_path(exe)` builder plus `CREATE_NO_WINDOW` (core
     already sets creation flags in projects/open.rs:88). Then `src-tauri/codex_env.rs`
     re-exports these, so transfer/hooks/transcript/strict are unchanged. This is
     **required** for identical behaviour: `CODEX_VERSION_CACHE` must stay one
     process-wide static shared by `transfer.rs:814` and update checks.
   - Tauri builds `MachineProber::new(ProberConfig::Process, Arc::new(npm_fetch), dirs::home_dir())`.
     `npm_fetch` stays in src-tauri over `updater::source::http_client`, so core gains no
     reqwest. Add `MachineProber`'s `Process` constructor (or `ProberConfig::Process`)
     to gpui/backend-real/clippy.toml `disallowed-methods`.
   - If keeping the slice smaller is preferred, an alternative is to leave
     `MachineProber` in src-tauri and give GPUI a stub prober for now. But then deps
     can't move, and GPUI shows nothing real.

### What stays in src-tauri

- `commands.rs` (all 8 commands; tracking ones become thin wrappers), `startup`,
  the thread spawn around `run_schedule`, `recovery_settled` (as the `settled` closure),
  `npm_fetch`.
- Run half: `start_run`, `pane_shell_family`, `spawn_watcher`, `live_sessions`
  (engine + `host::launch_for`) and the 10 `FakeBackend` tests.
- Seam for `start_run`. Choose one:
  - **(A, smallest)** Keep it as a free fn in src-tauri. Expose
    `AgentUpdates::{run_serial() -> MutexGuard<()>, is_current(&RunTicket), abandon(cli, String)}`
    and `RunTicket::command()` as `pub` (they're private today). The `FakeBackend` tests
    stay put.
  - **(B, recommended for the later slice)** Add a core trait now:
    ```rust
    pub trait UpdatePane {
        fn close_any(&self) -> Result<(), String>;                  // kill_live(agent_update, None)
        fn open(&self, cwd: &str) -> Result<u64, String>;           // spawn plain shell -> gen
        fn shell(&self) -> Result<Option<String>, String>;          // pane_shell
        fn type_line(&self, gen: u64, line: &str) -> Result<(), String>; // run_line
        fn close(&self, gen: u64) -> Result<(), String>;            // kill
        fn history(&self, lines: u32) -> Option<String>;            // read_history
    }
    ```
    `start_run` and `pane_shell_family` then move to core unchanged, and src-tauri adds
    `struct HerdrUpdatePane<'a>(&'a dyn PtyBackend)`. Run-half tests can stay in
    src-tauri through the adapter, so this slice stays small, and the later slice only
    wires GPUI.

### GPUI wiring (backend-real), after the core move

- `State` holds `AgentUpdates::new(Box::new(MachineProber::new(ProberConfig::Registry(home.registry), fetch, home.user_home)), sink, home)`.
  `Home` needs a `user_home` field. The sandbox gets a sandbox path (or `None`), and
  live gets `dirs::home_dir()` inside `Home::live`, which already allows the disallowed
  calls.
- `agent_updates_status` maps to `snapshot()`, `check(force)` to `check`, and
  `agent_update_skip` to `skip_at(&home.registry, ..)`. `agent_update_restart` calls
  `restart(cli, &[])` until GPUI can list live sessions. All are run through `self.job`
  (blocking: probes spawn processes and hit the network).
- `EmitSink` arms for status and run (§2). The schedule thread uses `settled = || true`
  (no herdr in the real backend yet).
- `fetch`: backend-real has no HTTP client. Either add `reqwest` blocking with rustls
  (copy src-tauri's ring-provider install) or pass `|_| None`, in which case latest is
  unknown and the state is `Unknown`. This needs a decision.
- Sandbox safety: a check spawns the user's real `claude/codex/agy --version` and goes to
  the network even in a sandbox. That's harmless (read-only), but the backend-real
  contract tests must use a fake prober.

### Risks

1. **Shared process caches.** `CODEX_VERSION_CACHE` (codex_env.rs:220) is shared with
   transfer, and the doctor shares the CLAUDE/AGY caches. Moving them must keep exactly
   one static each (move them to core and re-export, never duplicate).
2. **Config consistency for skip.** `skip_at` writes `registry`, and `skip_changed`
   re-reads through `prober.config()`. If the prober's config source isn't the same file,
   the skip "doesn't take". Construct both from the same `Home.registry`, and test it.
3. **deps ordering.** deps (doctor) imports `Prober`/`MachineProber`/`install_hint` from
   agent_updates. Keep the re-export paths, and move agent_updates before or with deps.
4. **Private API across the crate boundary.** Tests call `is_current` (mod.rs:1545), and
   `start_run` uses `run_lock`/`abandon`/`RunTicket.command` and private ticket fields.
   Option A widens visibility; Option B avoids it.
5. **`cfg!(windows)`** in `install_hint` (model.rs:146) and `start_run`'s `windows`
   argument behave the same in core. Some model tests assert OS-specific strings, so run
   them on all CI OSes as before.
6. **`resolve_active` semantics.** The Tauri `exe()` honours `KEITORA_PROJECT` and a cwd
   registry match. The GPUI `Registry` variant uses only the active entry. That's an
   intentional difference, so document it.
7. **No `MachineProber` tests today.** Add core tests for `ProberConfig::Registry`
   (temp registry with a configured provider path; `discover_cli_cached` can't be faked
   without an injection point, so consider `discover: fn(CliKind)->Option<String>` on
   the prober).
8. **GPUI has no restart/stop events** and no `RunPlan`/`SessionsEvent` model types.
   That's fine for this slice, but the later slice must add them.
