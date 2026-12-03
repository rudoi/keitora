# Research: cross-worktree driving, end to end (for #104)

Read-only map of the drive surface: what is pure, what is Tauri-coupled, what the GPUI
real backend needs. Citations are `file:line` at `330225a9`. Pattern to follow:
`plans/0101-gpui-backend-expand/proposal.md` (move code + tests into `keitora-core`, `src-tauri`
calls it, `EmitSink` seam in `crates/keitora-core/src/emit.rs:7`) and
`plans/0102-gpui-real-backend/proposal.md` (explicit `Home` paths, worker thread, sandbox guard).

## TL;DR

- **The drive state already lives in a Tauri-free crate.** Bindings, prompts, requests and
  turns are `keitora-tasks` tables (`crates/keitora-tasks/src/drive.rs:80` `DRIVE_DDL`,
  `drive_store.rs:255-760`). The CLI only reads and writes those tables, plus it reads
  `status.db`. It never calls the app or herdr (`crates/keitora-cli/src/drive.rs:5-8`, `:656`).
- **The UI's three actions are DB-only.** `drive_take_over` / `drive_pause` / `drive_release`
  and `drives_list` are four ~10-line wrappers over `LocalStore` (`src-tauri/src/drive.rs:2569-2670`).
  The module doc says so: "The DB-only drive commands ... work for any registered project, with
  or without a window" (`drive.rs:31-32`).
- **The request runner is the heavy part.** It executes `send`/`read`/`reset`/`swap`/`wake` rows
  against herdr panes (`drive.rs:1624-2500`). It needs the herdr `PtyBackend`, the session
  engine (`status.db` publisher), the `DispatchGate` and the `TransferRegistry`. It also needs the
  window for reset, swap and wake. The GPUI real backend runs no herdr server yet
  (`gpui/backend-real/src/real.rs:5-8`, `:340-347`), so the runner can't do anything useful there.
- **Minimal move:** a `keitora_core::drive` module holding the views and the three actions
  (~120 lines + 4 tests). RealBackend then wires `drives_list` and the three actions on a
  sandbox-guarded store, plus `DrivesChanged` events. A drive started by `keitora drive bravo`
  in a sandbox pane then shows in the rail. The pane banner also needs a *running* pane
  (see Risks).

## 1. Backend side

### 1.1 `src-tauri/src/drive.rs` (2799 lines). Map by region

| Lines | What | Pure / coupled |
|---|---|---|
| 1-32 | module doc (request lifecycle, open-set gating) | — |
| 42, 51-60 | imports: `tauri::State`, `crate::backend::{SharedBackend, SessionKey, ...}`, `crate::dispatch::*`, `crate::engine::*`, `TransferRegistry` | coupling roots |
| 62-89 | timeouts and event names `RESTART_EVENT="drive://restart"` (87), `SWAP_EVENT="drive://swap"` (89) | consts |
| 96-226 | `DriveReport`, `RuntimeInner` (open set, waiters, in_flight, sent holds, rechecks, pass queue, runner, cached stores), `Trigger`, `PassRunner` trait (189), `OpenChange` | pure state, std + tokio `mpsc` |
| 228-664 | `DriveRuntime` impl: `set_open` (281), `set_runner` (360), `request_pass` (367, coalescing), `take_due` (402), pending hints (429-436), send-settle holds (508, 538), `claim_recheck` (607), waiters (621), `report` (641) | pure, but `Instant::now()` and `keitora_tasks::now_ms()` read inline (e.g. 283). Clock not injected |
| 668-724 | `RestartMode`, `DriveRestartEvent`, `DriveSwapEvent` (Serialize payloads) | pure |
| 727-749 | **`DriveHost` trait**: emit_restart, emit_swap, worktrees_changed, current_cli, persist_cli, refresh_integration, schedule_pass | existing seam |
| 752-806 | `TauriHost`: `AppHandle.emit` (757, 762, 767), `UserConfig::load()` (772), `transfer::persist_worktree_cli` (781-789), `try_state::<SharedBackend>().refresh_integration()` (794-797), `try_state::<DriveRuntime>()` (801-804) | **Tauri** |
| 812-1175 | `Outcome`, `Parsed` + payload structs, `parse_request` (917), `clamp_lines` (959), `parse_provider` (967), `GateFacts`/`common_refusal` (988-1035), `sanitize_prompt` (1045), `state_refusal` (1080), `refusal_detail` (1099), `tail_cap` (1121), `swap_refusal` (1136), `is_older_than` (1156), `human_duration` (1163) | **pure** (`common_refusal` uses `crate::dispatch` refusal texts) |
| 1179-1200 | `Timeouts` | pure |
| 1202-1335 | `DriveEnv` (project, config, db_path, backend, registry, runtime, host, timeouts, engine) and its helpers: `store()` opens `LocalStore::open(db_path)` (1217) | herdr + engine handles |
| 1337-1466 | `Awake`, `SendGate`, `SessionSets` (`awake` 1369, `send_gate` 1386), `WaitFact` + `wait_reason_for`, `freshness_hold` | pure over engine `ProjectViews` types |
| 1472-1620 | `housekeeping` (expire/purge), `resolve` (writes row outcome), `PassLog`, `note_wait` | DB only |
| 1624-1943 | `run_pass` / `serve`: id-ordered pass; holds `DispatchGate` (1802, 1812, 1895); `engine.set_pending` (1696) | tokio + engine |
| 1944-2260 | `send_wait`, `wake_gate`, `run_auto_wake`, `FreshHold`, `deliver_send` (2146), `deliver_read` (2255) | **herdr** |
| 2263-2500 | `run_job`, `run_restart` (2310), `relaunch` (2342), `run_swap` (2433) | host events + waiters |
| 2505-2538 | `run_drive_requests<R: tauri::Runtime>`: `try_state` x5 (2512-2518), `project_stores::registry().by_name` (2521), `tauri::async_runtime::spawn` (2537) | **Tauri glue** |
| 2544-2601 | `PendingPromptView`, `DriveView`, `drive_views(&LocalStore)` | **pure over LocalStore** |
| 2604-2640 | `project_config` (`UserConfig::load()`, global), `project_store`, `release_in`, `take_over_in`, `pause_in` | pure apart from the global registry |
| 2643-2670 | `#[tauri::command]` `drives_list` (read-only open with fallback), `drive_release`, `drive_take_over`, `drive_pause` | thin glue |
| 2673-2719 | `drive_request_resolve` (`State<DriveRuntime>`), `drive_set_open_projects` (`State<SharedEngine>`, `project_stores::registry()/shared()`), `report_open_projects` | glue |
| 2722-2795 | `set_open_projects`, `could_unblock` (pure, 2734), `watch_engine` (2751), `request_pending_passes_in` (ReadStores) | engine/ReadStores |

**herdr / pane calls** (all through `SharedBackend = Arc<dyn PtyBackend>`, `src-tauri/src/backend/mod.rs:490,757`):
`terminated_keys` (drive.rs:1285, 1299), `agent_snapshot` (2155), `write_line` (2226, 2238),
`paste` (2233), `read_history` (2256), `refresh_integration` (796, via host).
**Engine calls**: `views` (1298), `project_evidence` (1309), `view` (2169), `note_delivery` (2211),
`set_pending` (1696), `set_window_open` (2727), `subscribe` (2752).

**Path resolutions (must become injectable):**
- `UserConfig::load()`, the process-global registry: `project_config` (2605), `TauriHost::current_cli` (772).
- `crate::project_stores::registry()` / `shared()` cache: 2521, 2693, 2699, 2771-2795.
- task DB = `config.tasks.db_path`: 2614, 2646, `DriveEnv.db_path` (1205, 2527).
- `transfer::persist_worktree_cli` writes the project registry (781-789).
- `status.db` = `keitora_tasks::status_db_path()` → `keitora_home()`, which honours `$KEITORA_HOME`
  (`crates/keitora-tasks/src/status_store.rs:110`, `home.rs:19`). Opened by the app at
  `src-tauri/src/host.rs:2272` and by the CLI at `crates/keitora-cli/src/main.rs:646, 664`.

**Events emitted by the drive code:**

| Event | Payload | Consumer |
|---|---|---|
| `drive://restart` (757) | `DriveRestartEvent {request_id, project, worktree, driver, mode: reset\|wake, fresh, replace}` (702) | `src/lib/driveEvents.ts` handlers (restart / launch the pane) |
| `drive://swap` (762) | `DriveSwapEvent {request_id, project, worktree, driver, to}` (717) | same: transfer flow + confirm |
| `worktrees://changed` (767) | `()` | rail re-read after a provider persist |

**DriveBanner consumes none of these.** It reads `drives_list` and refetches on
`sessions://changed` (`src/lib/drives.ts:41-52`). The host emits that event when the task DB's
session revision moves (`src-tauri/src/host.rs:2224`). The revision includes the driver, a
pending-prompt flag and the newest prompt id per session row
(`crates/keitora-tasks/src/local_store.rs:380-392`).

### 1.2 `src-tauri/src/pipeline.rs` (546) + `pipeline_tests.rs` (508, 9 tests)
Runs requested passes (`AppRunner: PassRunner`, 86-108, `tauri::async_runtime::spawn` 91/100);
`install` (119-125) sets the runner and `watch_engine`; `on_db_event` (35) uses
`project_stores`. The `Pipeline` thread (223-415) does the safety sweep, watcher supervision,
`status.db` presence rows (`publish_presence` 375) and health. `note_restarts` /
`window_restarts` (417-440) are pure. The tests don't use Tauri (they use a `Recorder: PassRunner`,
`pipeline_tests.rs:16`), but they depend on `watchers`/`health`/`StatusPublisher` from src-tauri.

### 1.3 `src-tauri/src/transcript.rs` (559) + tests (622, 19 tests)
Finds a finished turn's reply in the agent's transcript (the engine's `TranscriptSource`).
Already injectable through `TranscriptDirs` (53-70). The only ambient read is `from_env`:
`dirs::home_dir`, `CODEX_HOME`, `CLAUDE_CONFIG_DIR`, `crate::codex_env` (60-70), wired at
`host.rs:2280`. Pure file reads. The tests don't use Tauri. This file is for `wait` reply text, not
for the banner.

### 1.4 `src-tauri/src/engine/` (6023 lines; `tests.rs` 49 tests)
Session engine: pure `derive` (`engine/mod.rs:3-9`), `turns` (driven-turn completion → `drive_turns`
rows), `writer::StatusPublisher` (`status.db`). Coupled to herdr types:
`crate::backend::herdr::ops::Generation` (`mod.rs:30`, `derive.rs:14`, `model.rs:12`) and
`herdr::cli::{AgentInfo, AgentSessionKind}` (`model.rs:11`). It spawns on
`tauri::async_runtime::spawn_blocking` (`mod.rs:423`). Moving it means moving or abstracting
those herdr CLI types. That is a separate slice (#113/#103 territory), not needed for the banner.

### 1.5 `src-tauri/src/hooks.rs` (2678)
Relevant only because it installs the `keitora session gate` hook (`hooks.rs:39-54, 126`) that
brokers driven prompts into `drive_prompts` (`crates/keitora-cli/src/gate.rs:1-9`). No drive
runtime logic. A sandbox pane gets its hooks from the spawn, so this needs no change for #104.

### 1.6 The CLI (`crates/keitora-cli`) and how it talks to the app
**No IPC.** The app and the CLI share two channels:
1. **`tasks.db`** (the project's `config.db_path`, `main.rs:618`). Verbs bind, release and answer
   directly. Pane verbs (`send`, `read`, `reset`, `swap`, `wake`) insert a `drive_requests` row and
   poll it (`drive.rs:846` `poll_request`, `:903` `settle`).
2. **`status.db`**, read-only. Gives the app's presence, engine views, the herdr link and the last pass
   (`drive.rs:643-720` `presence_at`, `:1614` `open_status`, `:1620` `fresh_views`). It explains
   timeouts (`diagnose_timeout` 778).

| Verb | Handler | Needs the app? |
|---|---|---|
| `drive` | `cmd_drive` 471: `drive_bind` + hook-gate check | no |
| `release` | `cmd_release` 527 | no |
| `drives` | `cmd_drives` 562 (+ status.db fields) | no (richer with app) |
| `prompts` / `answer` | 1467 / 1590 (DB decisions; the gate hook polls them) | no |
| `wait` | `cmd_wait` 2005 (turns + status.db) | for turns: engine |
| `send` / `read` | 1011 / 1066 → request row | **yes** (runner + herdr) |
| `reset` / `swap` | `cmd_reset_swap` 1205 → request row | **yes** (runner + window) |
| `wake` | `cmd_wake` 1242 → request row | **yes** |

Paths: `UserConfig::load()` (`main.rs:632, 682, 1576`) and `status_db_path()`, both env-driven.
So a CLI run inside a sandbox pane (whose env is `Sandbox::shell_env`,
`gpui/backend-real/src/sandbox.rs:469-472`, which sets `KEITORA_HOME` and `KEITORA_CONFIG_HOME`)
writes the **sandbox** `tasks.db` and reads the **sandbox** `status.db`. Without the
runner, pane verbs stay pending until the CLI times out with a "no app" diagnosis
(`drive.rs:647` "No `status.db` to read"). That outcome is honest.

## 2. UI side

**React.** `DriveBanner.tsx` (55 lines) renders `driveBannerView(drive)` with Take over / Resume /
Release. `paneDrive(activity, session, view)` (`src/lib/drive.ts`) builds the input from three
sources. Actions go through `runDriveAction` (`src/lib/drives.ts:124-159`), which calls
`drive_take_over`, `drive_pause` (true/false) or `drive_release` (`src/lib/ipc.ts:505-520`).
`driveEvents.ts` (211) handles `drive://restart` and `drive://swap`, plus `drive_request_resolve`
and `drive_set_open_projects` (`ipc.ts:535-577`). That is the window half of the runner.

**GPUI (already ported, plans/0097).**
- Model: `gpui/model/src/drive.rs` (1312 lines, 37 tests): `pane_drive` (369) reads the session
  `driven_by`, the activity `driven_by`/`drive_paused`/`pending_prompts` and the view's
  `pending`/`forced_from`. `drive_banner_view` (474) and the lane facts (`build_lane_drive` 57,
  `with_drive_view` 99). The banner shows only while the pane is `Running`
  (`gpui/model/src/pane_overlays.rs:71,81`; departure 1 in `plans/0097-gpui-pane-overlays/parity.md:30`).
- Backend trait: `drives_list` (`gpui/backend/src/backend.rs:223`), `drive_take_over` /
  `drive_pause` / `drive_release` (292-295), `Event::DrivesChanged { project }` (104-105). There
  are no restart/swap events and no resolve/open-set methods: 0097 left the swap `report` effect
  unimplemented (`proposal.md:158`, `gpui/app/src/pane_overlay_store.rs:324`).
- App: `RailStore::pane_drive` (`gpui/app/src/store.rs:1294-1311`). The store refetches drives
  **only** on `DrivesChanged` or `ProjectChanged` (`store.rs:267, 278`). `SessionsChanged` does not
  refetch them (272), which differs from React. Actions: `Rail::drive_action` (`gpui/app/src/rail.rs:1218-1256`),
  from the banner via `PaneOverlaysEvent::Drive` (`gpui/app/src/focus/mod.rs:1466-1476`).
- Mock: `end_drive` (`gpui/backend/src/mock.rs:1209-1231`), `drive_pause` (1233-1244), trait impls
  (3676-3708), `drives_list` (3534), test hooks `set_drive_session` / `update_drive` (3264-3315).
  Tests: `mock_tests.rs:571, 610`; `mock_overlay_tests.rs:308`.
- **Mock vs real divergences** (a contract suite will catch them):
  1. `drive_take_over` in the mock **ends the binding** (`mock.rs:3683` → `end_drive`;
     asserted at `mock_tests.rs:613`). The real store **keeps the binding** and escalates the
     pending prompts (`crates/keitora-tasks/src/drive_store.rs:452-462`).
  2. Take over of an undriven worktree: the real store returns `Ok(0)` (`drive_store.rs:456`); the mock
     returns `NotFound`.
  3. Release or pause of an undriven worktree: the real store returns a `conflict` ("@x isn't driven",
     419-421, 434), which `drive.rs` turns into a `String`. The mock returns `NotFound`.
  4. Release in the mock also clears the session's `brokered` flag. In the real app the hook row does
     that later.
- Real backend today: `drives_list` returns empty (`real.rs:748-750`); the three actions are
  `not_yet(DRIVING)` (`real.rs:788-798`). `worktree_activity` **already** carries drive fields from
  core activity (`crates/keitora-core/src/activity/mod.rs:70-78, 196-199`; `real.rs:733-735`).
  `sessions_list` is the hook rows (`real.rs:706-713`). So lane badges and the activity half of
  `pane_drive` work today.

## 3. UI-facing vs agent-facing

| Verb | Where | GPUI needs |
|---|---|---|
| drives list, take over, pause/resume, release | **UI** (Backend trait) | **yes, minimal** |
| drive, release, drives, prompts, answer, wait | CLI → tasks.db / status.db | nothing (works with no app) |
| send, read | CLI → request row → runner (herdr) | runner + PtyBackend for the isolated server (after #103) |
| reset, wake, swap | CLI → row → runner → window event → pane restart / transfer → resolve | runner + new Backend events/methods + pane wiring (later) |

**Minimal path for "CLI drive in sandbox → DriveBanner → actions work":**
1. `drives_list(project)`: open the project's DB read-only by resolved name through the Home
   registry (`State::load`, `real.rs:173`, then `project_config_by_name`) and map `DriveView` with a
   serde round trip into `keitora_ui_model::DriveView` (`gpui/model/src/types.rs:350-372`; note that
   `kind` becomes a `PromptKind` enum and `escalate_after_s` a `u64`).
2. The three actions run on a **writable store that the sandbox guards**, the same rule as
   `tasks.rs:84-106` (`writable_store`: refuse with no sandbox, refuse a DB outside it via
   `sandbox::inside`, `sandbox.rs:551`). Today that guard covers the active project only. Drives
   need it **by resolved name**, because actions never need the project to be active
   (`drives.ts:121`). After a successful action, send `DrivesChanged{project}` and `SessionsChanged`.
3. External changes (the CLI binding, a prompt arriving): `poll.rs` already detects session-revision
   moves per DB (`poll.rs:44-80`, emits `SessionsChanged` at 119). Map each moved DB back to its
   project and also send `DrivesChanged{project}`. Alternatively, have the store refetch drives on
   `SessionsChanged` as React does. Gaps: the revision ignores `paused`, `escalate_after` and
   `forced_from`, and it covers only worktrees that have a `worktree_sessions` row
   (`local_store.rs:380-392`). A CLI `drive` on a worktree with no hook row yet moves nothing. Consider
   a `drives_revision()` in keitora-tasks (`MAX(rowid)`, `COUNT`, `SUM(paused)` over `drives` +
   `drive_prompts`) for the poll.
4. The banner draws only over a `Running` pane, so a real terminal is required (#103 isolated
   server). Without one, the lane badge, chip and menu still show and the menu actions work.

## 4. Existing tests

| Suite | Tests | Moves unchanged? |
|---|---|---|
| `src-tauri/src/drive_tests.rs` | 117 | 4 are DB-only and move with slice A: `drive_views_carry_pending_prompts` (2502), `take_over_counts_and_marks_prompts_for_the_human` (2533), `release_and_pause_escalate_pending_prompts` (2551), `event_payloads_use_snake_case_keys` (2572). They need the fixture's `store()`/`prompt()` helpers (`fixture()` 2607), re-made over a temp `LocalStore`. Pure helper tests (`payloads_parse_per_kind...` 342, `read_lines_default_and_clamp` 416, `providers_parse...` 429, `state_refusals_name_the_state` 823, `swap_to_the_current_provider...` 2486, `wait_reason_for_pins_every_string` 3563) move with slice B. The rest run the pass over `FakeBackend` + `SessionEngine` + `tauri::async_runtime::block_on` (`drive_tests.rs:2-15, 271, 324`) and stay until the runner moves |
| `pipeline_tests.rs` | 9 | no Tauri, but tied to src-tauri `watchers`/`health` |
| `transcript_tests.rs` | 19 | pure; could move whole with `transcript.rs` (no #104 need) |
| `engine/tests.rs` | 49 | herdr types; separate slice |
| `crates/keitora-cli/src/drive_tests.rs` | 101 | already Tauri-free; stays |
| gpui `mock_tests` (2 drive), `mock_overlay_tests` (16, 1 drive), `real_tests` (39; 1 asserts empty drives at :99), `contract.rs:506` (`drives_list` ok-or-unavailable) | | tighten into a drive contract |

## 5. Recommendation

### Slice A (for #104, minimal): `keitora_core::drive`
Move from `src-tauri/src/drive.rs` (~120 lines, plus the 4 tests at ~110 lines):
- `PendingPromptView`, `DriveView` (2546-2567), `drive_views(&LocalStore)` (2570-2601).
- `release_in`, `take_over_in`, `pause_in` (2618-2640), renamed `release` / `take_over` / `pause`.
- New, path-taking: `drives_at(db: &Path)` (the read-only-then-creating open from 2646-2650), and
  `open_writable(db: &Path)`. **No registry lookup in core.** The caller resolves `db_path`.
- `src-tauri` keeps `project_config` (`UserConfig::load`) and the four `#[tauri::command]` wrappers
  that call core (~30 lines). It re-exports `DriveView` so `crate::drive::DriveView` users stay as they are.
- Add a wire-parity test that the JSON keys match what `src/lib/ipc.ts:480-502` and
  `keitora_ui_model::DriveView` read (the same guard 0101 used).

RealBackend (~100 lines + tests): `drives_list` / `drive_*` on the worker; a by-name
`project_db(resolved)` that filters through `State::load` (which already drops out-of-sandbox
projects, `real.rs:173-186`) and a `writable_db(resolved)` with the `tasks.rs:84-106` guard;
`DrivesChanged` after actions and on poll moves. Contract: `World` gains drives and pending
prompts (seeded by `Sandbox::create` through `LocalStore::drive_bind` / `drive_prompt_insert`, as
`write_hook` does at `sandbox.rs:302`); contract tests for list shape, take over (binding stays,
count), pause flag, release removes, undriven errors, and events. **Fix the mock** to match
divergences 1-3 (~40 lines + 2 test updates).

### Slice B (optional, cheap): pure request helpers
`Outcome`, `Parsed` + payloads, `parse_request`, `clamp_lines`, `parse_provider`, `sanitize_prompt`,
`state_refusal`, `tail_cap`, `swap_refusal`, `is_older_than`, `human_duration`, `Timeouts`,
`RestartMode` / events (`drive.rs:668-724, 812-1200`, ~400 lines, ~8 tests). `common_refusal` /
`refusal_detail` pull refusal texts from `crate::dispatch` (`dispatch.rs:163, 219, 688`). Move those
texts too, or leave these two behind. This slice gives GPUI nothing by itself. Do it only if the runner
follows.

### Slice C (defer until the isolated server, #103, is in): the runner
`DriveRuntime` + `run_pass` + deliver/restart/swap (~2000 lines, ~100 tests). Seams to add:
- **Pane I/O**: a core trait carrying exactly what drive uses (`terminated_keys`, `agent_snapshot`,
  `write_line`, `paste`, `read_history`, `refresh_integration`). `PtyBackend` impls it in src-tauri;
  GPUI implements it over its isolated herdr client.
- **Engine views**: needs `ProjectViews`/`KeyView`/`AgentObs`/`HookEvidence` in core, which drags
  in the engine's herdr types (`engine/model.rs:11-12`). Its own slice.
- **Host**: `DriveHost` (727) is already the seam. Replace `emit_*` with `EmitSink` events
  (`drive://restart`/`swap` JSON) and make `current_cli`/`persist_cli` take the Home registry.
- **Clock**: `Instant::now()`/`now_ms()` are inline (283, 1300, 1625). Add a clock seam, or
  keep the tests' short `Timeouts`.
- **Spawner**: `tauri::async_runtime::spawn` (2537, pipeline 91) → an injected `Fn(Job)`.
  `DispatchGate` (`dispatch.rs:47`, a tokio Mutex) and `TransferRegistry` move or get a trait.
- **status.db path**: `StatusPublisher::open(path, ...)` already takes a path; the host passes
  `status_db_path()` (`host.rs:2272`). GPUI must pass `Sandbox::keitora_home()/status.db` and never
  call `status_db_path()`, which reads process env.
- GPUI then also needs Backend `Event::DriveRestart` / `Event::DriveSwap` and
  `drive_request_resolve` / `drive_set_open_projects` methods, plus the window half of
  `driveEvents.ts` in the shell.

### Risks
- **Live-home leakage.** Every core entry must take a DB path. `UserConfig::load()` and
  `status_db_path()` read `KEITORA_CONFIG_HOME`/`KEITORA_HOME`, and RealBackend must never set those
  in its own process (0102 R1). Guard writes with the `inside(root, db)` check *at open time* (a
  registry can be edited between load and write). Reads go through `State::load`'s
  `filter_registry` (`sandbox.rs:492`). With `--live-home` (the user's sign-off), refuse drive writes
  as `tasks.rs:90-93` refuses task writes.
- **No server outside the sandbox.** The runner (slice C) touches panes. Until it can be
  constructed only with the isolated server's client (`gpui/terminal/src/isolated/`, which refuses
  `KEITORA_HOME` paths), keep `send`/`read`/`reset`/`swap`/`wake` unserved, so rows expire with the
  CLI's "no app" diagnosis. Never point a GPUI runner at the live herdr (0102: `--backend real`
  refuses `--terminals scratch`).
- **Two runners on one DB.** If the Tauri app and a GPUI app ever served the same `tasks.db`, both
  would run passes. Rows are compare-and-set (`drive.rs:1-5`), but the window halves would race.
  Sandbox-only keeps them apart.
- **Banner visibility.** It needs a `Running` pane (pane_overlays.rs:81). Without #103, only the
  lane shows the drive. Plan the demo or test accordingly.
- **Refresh trigger gap** (§3 item 3). Without a drives revision or a `SessionsChanged` refetch,
  CLI-side changes reach the GPUI banner late or never.
- **Mapping strictness.** An unknown prompt `kind` fails the `PromptKind` mapping. Drop the row
  with a log line, as 0102's mapping does.
