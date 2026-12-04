# 0104 transfer: Claude<->Codex transfer, switch and handoff

Binding design after refine cycles 1 and 2. Types and the guard are in `seams-and-guard.md` (**SG**);
drive is `drive.md`; updates are `agent-updates.md`. Paths are repo-relative; line numbers are at HEAD
(`b571ba86`) and may drift by a few lines. "0103:" marks a path on the unmerged branch
`llm/andrew/keitora/0103-gpui-real-terminals` (#103).

## 1. Stage 1: the move (src-tauri to `crates/keitora-core`)

Two commits, each with the count proof (§1.3). Re-exports keep every `crate::` path in `src-tauri`
compiling. Core gains `keitora_core::transfer` (new dir `crates/keitora-core/src/transfer/`).

### 1.1 Stage 1a: prerequisites (no behaviour change)
Move, then re-export from the old path:

| Item (from) | To | Old path becomes |
|---|---|---|
| `ResumeRecord` (`src-tauri/src/backend/mod.rs:324`) | `keitora_core::transfer::ResumeRecord` (in `transfer/mod.rs`) | `pub use` in `backend/mod.rs` |
| `CODEX_NO_UPDATE_CHECK` (`backend/herdr/agent.rs:27`) | `keitora_core::agent_updates::version::CODEX_NO_UPDATE_CHECK` | `pub use` in `herdr/agent.rs` |
| `truncate_at_char_boundary` (`backend/herdr/mod.rs:1639`) and its test (`:9118`) | `keitora_core::procs::truncate_at_char_boundary` | `pub(crate) use` in `herdr/mod.rs` |
| `src-tauri/src/backend/platform.rs` whole (`kill_group_kill`, `process_is_alive`, 3 tests) | new `crates/keitora-core/src/platform.rs` (`pub mod platform;` in `lib.rs`; `process_is_alive` under `#[cfg(any(test, feature = "test-support"))]`) | `platform.rs` = `pub use keitora_core::platform::kill_group_kill;` plus `#[cfg(test)] pub use ...::process_is_alive;` |
| `transfer_registry.rs` whole, 32 tests | `keitora_core::transfer::registry` (`transfer/registry.rs`); `global`, `trail`, `trail_warn` stay | `src-tauri/src/transfer_registry.rs` = `pub use keitora_core::transfer::registry::*;` |
| `codex_env.rs` minus `probe_codex_env_from_machine`, `codex_version`, `invalidate_codex_version`, `probe_codex_version`, `CODEX_VERSION_CACHE`; 11 tests minus any that call those | `keitora_core::transfer::codex_env` (`transfer/codex_env.rs`) | `src-tauri/src/codex_env.rs` keeps the five excluded items and `pub use keitora_core::transfer::codex_env::*;` |

- Core `Cargo.toml`: add `[target.'cfg(unix)'.dependencies] nix = { version = "0.29", features = ["signal"] }`
  and the `windows` feature `Win32_System_Threading`. The unix side can't be compiled here; it is owed to
  CI (P10).
- Visibility: `codex_home_dir` (`codex_env.rs:131`) becomes `pub`; `registry::begin_at` and the other
  `pub(crate)` registry items Tauri tests call become `pub`.
- `transfer_registry.rs` users outside transfer (`dispatch.rs`, `drive.rs`, `backend/mod.rs`,
  `backend/herdr/strict.rs`, `engine/tests.rs`) are untouched.
- The `backend-real` clippy bans for `global`/`trail`/`trail_warn` land in 1a (SG §3.5).
- Core `transfer/mod.rs` at this point is just `pub mod registry; pub mod codex_env; pub use
  ...::ResumeRecord;` with `ResumeRecord` defined in it.

### 1.2 Stage 1b: split `transfer.rs` (6830 lines) and `agent_switch.rs`
Lift out the ambient reads while moving (C6-C9): they become parameters. Nothing else is rewritten.

| Core file | Receives (names at HEAD) |
|---|---|
| `transfer/mod.rs` | wire types `ConfirmPreview`, `HandoffSummary` (+`unavailable`), `TransferOutcome`, `TransferFailure` (+`user_copy`, `details`), `SkipReason`, `TransferPhase`, `TransferProgress`, `ProgressPhase`; the constants at `transfer.rs:65-124` (`IMPORT_DEADLINE`, `LEDGER_FILE`, `HANDOFF_PROMPT`, `HANDOFF_SCHEMA`, `UPGRADE_MSG`, `EXTERNAL_AGENT_IMPORT_COMPLETED`, ...); `preview_source_check`, `source_cli`, `is_transfer_pair`, `check_transfer_pair`, `resolve_project`, `changes_worktrees`, `outcome_for`, `resume_record_for`, `intent_label`, `outcome_trail`, `env_trail`, `progress_payload`, `PersistPlan`, `keeps_claude`, `persist_plan`, `CommitCancel`, `Committed`, `commit_then_persist`; new consts `TRANSFER_PROGRESS = "transfer://progress"`, `WORKTREES_CHANGED = "worktrees://changed"` |
| `transfer/app_server.rs` | `AppServer<W>`, `Frame`/`classify`, `StderrRing`, `pump_stderr`, `pump_stdout`, `HandshakeInfo`, `ReqErr`, `Teardown`, `SpawnError`, `AppServer::spawn`, `apply_codex_env`, `teardown_child`, `kill_process_tree_windows`, `run_bounded`, `pub use ...::version::cli_command as codex_command`; `configure_command` calls become `crate::procs::hide_window`; `crate::backend::herdr::truncate_at_char_boundary` becomes `crate::procs::truncate_at_char_boundary`; `kill_group_kill` becomes `crate::platform::kill_group_kill` |
| `transfer/import.rs` | `ImportResult`, `ProgressFn`, `TrailFn`, `ImportCtx`, `import_over`, `fail_with`, `result_from_req_err`, `judge_completion`, `judge_failures`, `normalize`, `migration_payload` and its serde structs (field order untouched), the `ledger_*` functions, `run_claude_import`, `ImportKnobs`, `run_claude_import_with`, `release_server`, `jsonl_under_home_projects`. `run_claude_import` takes `home: Option<PathBuf>` instead of calling `dirs::home_dir()` (C6) |
| `transfer/transcript.rs` | `claude_projects_dir_from`, `claude_session_file_exists`, `claude_project_has_sessions`, `encode_project_dir`, `encoded_cwd_dir_name`, `validate_jsonl_in_dir`, `claude_jsonl_contained`, `pick_jsonl`, `selection_trail`, `session_id_from_jsonl`, `build_preview`, `first_user_line`, `truncate_chars`; `claude_project_dir`, `confirmed_claude_jsonl`, `find_live_claude_jsonl` gain a leading `projects: &Path` parameter (C7) |
| `transfer/handoff.rs` | `HANDOFF_SCRATCH_SEQ`, `summary_args`, `summary_command`, `run_codex_handoff_summary`, `summarize_with_writer_retry`, `SUMMARY_*` consts, `is_active_writer_error`, `format_handoff_prompt`, `handoff_summary_path`, `write_handoff_summary`; these take `scratch: &Path` instead of calling `transfer_scratch_dir()` (C8) |
| `transfer/fake_app_server.rs` | `src-tauri/src/transfer/fake_app_server.rs`, first and unchanged but `pub(super)` becomes `pub`; `#[cfg(any(test, feature = "test-support"))]` |
| `transfer/persist.rs` | `persist_worktree_cli_at` (not the resolving `persist_worktree_cli`) |
| `transfer/switch.rs` | `check_switch`, `SwitchPlan`, `switch_plan` from `agent_switch.rs` (6 pure tests) |

**Stays in `src-tauri/src/transfer.rs`** (glue; N8): `release_session_with` and `release_codex_session`
(they take `&dyn PtyBackend`), `record_resume`, `refuse_terminated`, `with_recovery_lock`,
`persist_under_gate`, `off_runtime`, `load_project`, `TransferCtx`, `ProgressEmitter`, the two async
bodies `transfer_claude_to_codex` and `transfer_codex_to_claude`, every `#[tauri::command]`,
`claude_projects_dir()` (the resolver), the resolving `persist_worktree_cli`, thin wrappers over the three
transcript functions that call `claude_projects_dir()?` first, and wrappers for `handoff_summary_path`/
`write_handoff_summary` that pass `transfer_scratch_dir()?` (a src-tauri fn; `std::env::temp_dir()
.join("keitora-transfer")`, created on use). `agent_switch.rs` keeps `switch_worktree_cli` and
`discover_target`. `pub(crate)` items Tauri still calls from core become `pub`: `commit_then_persist`,
`CommitCancel`, `Committed`, `handoff_summary_path`, `persist_worktree_cli_at`, `check_switch`,
`switch_plan`, `SwitchPlan`, `source_cli`, `is_transfer_pair`.

**Tests that stay** (13): `a_transfer_holds_its_session_out_of_recovery_until_it_returns` (`:3401`),
`a_terminated_session_is_refused_before_anything_changes` (`:3468`), the four `release_codex_session_*`
(`:6261-6309`), `persist_under_gate_holds_gate_only_during_persist` and its sibling (`:6379`, `:6392`),
`claude_projects_dir_honours_claude_config_dir` (`:3837`, `set_var`), and agent_switch's four
`FakeBackend` tests (`agent_switch.rs:181-318`). **Everything else moves** (165), including the 35
`fake_app_server` harness tests, the four `real_spawn_smoke_*` tests (their `process_is_alive` helper is
core's, `crate::platform`), and `transfer_code_never_resolves_the_active_project`, which is rewritten (SG
§3.5) and keeps its name.

### 1.3 The count proof (m6)
Baseline, recorded before 1a: `keitora` lib tests **1706**, `keitora-core` lib tests **582**; **178** of the
`keitora` tests sit under `transfer::`, `transfer_registry::`, `codex_env::` and `agent_switch::`.
Commands: `cargo test -p keitora --lib -- --list` and `cargo test -p keitora-core --lib -- --list`,
counting lines ending `: test`, run on this machine only when the load rule allows (build, no test run).
Write the four numbers and the moved list into the commit message of each of 1a and 1b.
- After 1a: `keitora` = 1706 - M1a, `keitora-core` = 582 + M1a, where M1a = 32 (registry) + 11 (codex_env)
  + 3 (platform) + 1 (truncate) = **47**. Sum stays 2288. Any `codex_env` test that calls a stayed item
  stays; then M1a drops by that count and the commit lists it.
- After 1b: another 165 - 43 = **122** move (the 43 of the 178 already moved in 1a), so `keitora` = 1706
  - 47 - 122 = **1537** and `keitora-core` = 582 + 47 + 122 = **751**, sum 2288. Both commits add no tests.
- If a total differs, the difference is named test by test before the commit (a renamed or lost test is a
  bug).

## 2. Stage 2: the steps (`keitora_core::transfer::steps`) and the flow

New file `transfer/steps.rs`. Every function is sync, takes its dependencies, and reads nothing ambient.
Types are in SG §1. Tauri calls these steps inside its existing structure (R-M1).

```rust
pub fn resolve_env(probe: &CodexEnvProbe<'_>) -> Result<CodexEnv, String>;     // message of resolve_codex_env's Err
pub fn not_found(message: String) -> ImportResult;                            // CodexNotFound, empty tail
pub fn probe_version(l: &dyn CodexLauncher, exe: &VettedExe, env: CodexEnv, home: &TransferHome) -> CodexEnv;
pub fn confirm_transcript(home: &TransferHome, cwd: &Path, jsonl: &str) -> Result<PathBuf, String>;
pub fn pick_transcript(home: &TransferHome, cwd: &Path, confirmed: Option<PathBuf>) -> Result<PathBuf, ImportResult>;
pub fn run_import(l: &dyn CodexLauncher, exe: &VettedExe, home: &TransferHome, env: &CodexEnv, cwd: &str,
    jsonl: &Path, cancel: Arc<AtomicBool>, progress: &ProgressFn<'_>, trail: &TrailFn<'_>) -> ImportResult;
pub fn release_session(panes: &dyn PaneControl, key: &SessionKey, timeout: Duration, poll: Duration)
    -> Result<(), String>;
pub fn summarize(l: &dyn CodexLauncher, exe: &VettedExe, home: &TransferHome, env: &CodexEnv, cwd: &str,
    resume: Option<&str>) -> HandoffSummary;                                   // retry, then ::unavailable on Err
pub fn write_handoff(home: &TransferHome, project: &str, worktree: &str, s: &HandoffSummary) -> Result<(), String>;
pub fn inject(home: &TransferHome, panes: &dyn PaneControl, key: &SessionKey, max_len: Option<usize>)
    -> Result<bool, InjectError>;
pub enum InjectError { TooLong, Pane(PaneError), Other(String) }
pub struct SinkProgress { /* Arc<dyn EmitSink>, project, worktree, base_ms, since */ }   // emits TRANSFER_PROGRESS
```
Binding constraints:
- `resolve_env` doesn't probe the version (N6). Claude->Codex calls `probe_version` separately; Codex->Claude
  never probes (`transfer.rs:961-963` today). `run_import` builds `ImportKnobs { home: home.user_home.clone(),
  deadline: now + IMPORT_DEADLINE, ledger_window: LEDGER_WINDOW, ledger_poll: LEDGER_POLL }`, runs
  `home.contain` after the handshake (SG §1.1), spawns through `l.spawn_app_server`.
- `release_session` is `release_session_with` over `PaneControl`: `live_gen`, then `kill`, then poll
  `is_live`; error texts byte for byte: `list daemon sessions before Codex handoff: {e}`,
  `kill live Codex session on `{worktree}`: {e}`, `timed out waiting for the live Codex session on
  `{worktree}` to exit before summarizing`.
- `inject`: path = `handoff_summary_path(&home.scratch, &key.project, &key.worktree)`; absent file ->
  `Ok(false)`; read, parse, `format_handoff_prompt`; `Some(max)` and `prompt.len() > max` -> `Err(TooLong)`
  and the file is kept; `panes.write_line(key, &prompt, 60)` (the constant `HANDOFF_SUBMIT_DELAY_MS`
  moves to core); the file is removed only after `Ok`, best effort; `Ok(true)`. Tauri calls it with `None`
  and maps errors to the same strings as today (`read handoff {path}: {e}`, `parse handoff {path}: {e}`).
- Inside Tauri's `commit_then_persist` closure, after `mark_committed`, stay in this order and place: the
  `Persisting` emit, the `Persist` trail, `persist_worktree_cli`, `record_resume` (N7). The switch's
  `refresh_integration` runs after the recovery lock is released and before the `worktrees://changed` emit.
  `changes_worktrees` emits after the recovery lock.
- `WRITER_RELEASE_TIMEOUT` and `WRITER_RELEASE_POLL` move to `steps.rs` in this stage and are re-exported
  from `crate::transfer`. Tauri keeps `release_session_with(client: &dyn PtyBackend, key, timeout, poll)`
  and `release_codex_session` as one-line wrappers over `steps::release_session(&TauriPanes(client), ..)`,
  so the four kept `release_codex_session_*` tests are unchanged. Add one kept test,
  `tauri_panes_keep_the_list_kill_poll_order`, asserting the `FakeBackend` calls `ListSessions, Kill,
  IsLive` in that order.
- `src-tauri` `tauri_home()` (SG §1.1) and `SystemLauncher { taskkill: "taskkill", version: codex_version }`
  are built per call inside `spawn_blocking`. Tauri's `launch`/strict code is untouched.

### 2.1 The GPUI flow (`keitora_core::transfer::flow`)
```rust
pub struct Flow<'a> {
    pub home: &'a TransferHome, pub panes: &'a dyn PaneControl, pub launcher: &'a dyn CodexLauncher,
    pub registry: &'a TransferRegistry, pub sink: Arc<dyn EmitSink>, pub vet: &'a dyn Vet,
    pub probe: &'a CodexEnvProbe<'a>,
}
pub trait Vet { fn exe(&self, exe: &str) -> Result<VettedExe, String>; fn paths(&self, cwd: &Path, jsonl: Option<&Path>) -> Result<(), String>; }
pub struct Req<'a> { pub project: &'a str, pub worktree: &'a str, pub user: &'a UserConfig,
    pub config: &'a ProjectConfig, pub jsonl: Option<String>, pub target: CliKind }
pub enum FlowError { Refused(String), Failed(String) }       // guard refusal vs everything else
pub fn claude_to_codex(f: &Flow, g: &OwnedTransferGuard, r: &Req) -> Result<TransferOutcome, FlowError>;
pub fn codex_to_claude(f: &Flow, g: &OwnedTransferGuard, r: &Req) -> Result<TransferOutcome, FlowError>;
pub fn switch(f: &Flow, g: &OwnedTransferGuard, r: &Req, target_available: bool) -> Result<TransferOutcome, FlowError>;
```
`Vet` is implemented by `flows/guard.rs` (SG §3); its `Err` becomes `FlowError::Refused`
(-> `BackendError::Unavailable`); any other `Err(String)` is `Failed`. The guard's order **before any
state change** is pinned by the core test `flow_vets_before_it_releases_the_session`, over a `Vet` that
refuses: no `PaneControl` call is recorded and no registry write happens. Tauri's order stays pinned by
its moved and kept tests; there is no cross-host order test (N7).

`claude_to_codex` order: (1) `r.config.worktree_path` cwd; `vet.paths(cwd, None)`; (2) if `r.jsonl`:
`confirm_transcript` then `vet.paths(cwd, Some(&confirmed))`; (3) `resolve_env(probe)`: `Err` ->
`not_found` result, skip to step 8; else `vet.exe(&env.exe)` (`Err` -> `Refused`, nothing ran);
(4) `probe_version`; trail `Env`; (5) `pick_transcript`; trail `Import` with `selection_trail`;
(6) `run_import` with `SinkProgress` and `registry.trail_on`; (7) trail `Classify`; (8) cancel flag set ->
`Cancelled`; (9) `persist_plan(&result, session_id_from_jsonl(..))`: `Err(e)` -> `Failed(e)`, `Ok(None)` ->
`Cancelled`; (10) `commit_then_persist(registry, .., CommitCancel::Honour, closure)` where the closure
emits `Persisting`, trails `Persist`, runs `persist_worktree_cli_at(&home.registry, ..)` and
`panes.set_resume_record` (best effort, trail on error); (11) map the commit result as Tauri does
(`outcome_for`).
`codex_to_claude` order: `vet.paths(cwd, None)`; `resolve_env`; **if it resolved, `vet.exe` (a refusal
returns before anything is touched)**; a resolve `Err(message)` is kept and only becomes an unavailable
summary after the release (Tauri's behaviour); `release_session` (Fatal on `Err`); `summarize` (or
`HandoffSummary::unavailable(&message)`); `commit_then_persist(.., CommitCancel::Ignore, ..)` with
`write_handoff` then `persist_worktree_cli_at(.. CliKind::Claude, ProviderIds::keep())`; `Done`.
`switch` order: `check_switch(current, target, target_available)`; `release_session`;
`commit_then_persist(.. Ignore ..)` with `switch_plan(target)`: `persist_worktree_cli_at(plan.cli,
plan.ids)` then `panes.set_resume_record(plan.resume)`; `Switched{from, to}`. No `refresh_integration`
(the sandbox herdr's integration belongs to #103).

New core tests (all `tempfile` registries; never the live path, `live-path-guard` aborts otherwise):
the `flow_vets_before_it_releases_the_session` test above; `claude_to_codex_persists_codex_and_the_thread`;
`a_cancel_before_the_commit_changes_nothing`; `a_failed_import_still_switches_to_a_fresh_codex`;
`codex_not_found_keeps_claude`; `codex_to_claude_writes_the_handoff_then_flips_the_cli`;
`a_missing_summary_still_completes_the_move`; `switch_clears_the_target_id`; `inject_keeps_the_file_when_too_long`;
`inject_removes_the_file_after_writing`; `inject_without_a_file_is_false`.

## 3. Real backend wiring (`gpui/backend-real/src/flows/transfer.rs`, new)

Files (all new): `gpui/backend-real/src/flows/{mod,guard,transfer,drive,agent_update,fakes}.rs`;
`flows/fakes.rs` and `flows/tests.rs` are `#[cfg(test)]`. `lib.rs` gains `mod flows;`.
`State` (`real.rs`) gains `guard: Arc<FlowGuard>`, `transfers: TransferRegistry` (`TransferRegistry::new()`,
never `global`), `holds: Arc<Holds>`, `panes: Arc<dyn PaneControl>` (`NoPanes` until stage 7, then
`SessionPanes`), `launcher: Arc<dyn CodexLauncher>` (production `SystemLauncher { taskkill:
%SystemRoot%\System32\taskkill.exe, version: unused }`; tests `FakeLauncher`). `Tools::discover` becomes
`pub(crate)` for the switch's availability.

`RealBackend` methods (all start with `guard.require_sandbox("<noun>")`; `Unavailable` otherwise):
- `transfer_worktree(project, worktree, to, jsonl)` / `switch_worktree_cli(project, worktree, to)`: spawn
  one `std::thread` named `keitora-real-transfer` per call (never the rail worker, never the session
  worker), result back over a `futures::channel::oneshot`; a thread panic answers
  `Failed("the transfer thread panicked")`. The thread holds `Weak<State>`.
  Body: resolve `project` (resolved name) with `State::load()` then
  `UserConfig::project_config_by_name`; `NotFound("project <p>")` on none. `registry.begin_owned` ->
  `Failed("a transfer or switch is already in progress for this worktree")` on `AlreadyTransferring`.
  `holds.hold(key)` (SG §4). `panes.is_terminated(key)` ->
  `Failed("session is terminated; launch it before transferring")` (`"... switching"` for a switch).
  `check_transfer_pair(source_cli(..), to)` (`Failed(e)`). Then `claude_to_codex` / `codex_to_claude` /
  `switch` (§2.1) with `Req { project: <resolved>, .. }`. The `Weak<State>` is upgraded again right
  before `commit_then_persist`; a dead backend returns `Cancelled` and persists nothing.
  After the hold guard drops, `WORKTREES_CHANGED` is emitted when `changes_worktrees(&result)`
  (a switch always emits).
- `FlowError::Refused(m)` -> `BackendError::Unavailable(m)`; `Failed(m)` -> `BackendError::Failed(m)`.
- **Reply mapping (m9).** The core `TransferOutcome` becomes the model's with `map_one`; one that doesn't
  map answers `Failed("unreadable transfer outcome")`. Only events are dropped. Test
  `flows::tests::every_outcome_maps`: every `TransferOutcome` variant, and `Fresh` once per each of the
  seven `TransferFailure` variants, maps to the model's matching variant (`Fresh.reason_text` kept).
- `cancel_transfer(project, worktree)` and `transfer_settled(project, worktree)`: answered at once on the
  caller's thread with `registry.request_cancel` / `registry.settle` (no queue behind an import); each
  still starts with `require_sandbox`. Cancel after the commit is a registry no-op.
- `inject_handoff_summary(project, worktree)`: on the session worker (`session_job`; it sleeps 60 ms);
  `steps::inject(&guard.transfer_home()?, &*panes, key, Some(8 * 1024))`; `Ok(b)` -> `b`;
  `Err(TooLong)` -> `Unavailable("the handoff summary is over 8 KiB")` (N15, a departure: Tauri types any
  length); `Err(Pane(Refused(m)))` -> `Unavailable(m)`; others `Failed`. The key's project is the resolved
  name, on write and inject alike (m10). The handoff file lives in `<sb>/transfer`; a `transfer` folder
  that resolves outside the sandbox (a junction) refuses in `transfer_home()` (test, Windows only,
  junction made with `cmd /C mklink /J`).
- Handoff path and file names are exactly today's: `<scratch>/<enc(project)>__<enc(worktree)>__handoff.json`.
- Restart stays the overlay's `Backend::session_restart` (#103); stage 7 teaches #103's launch
  `ResumeArg` and launch-by-CLI (§5).

Tests (`flows/tests.rs`, over `FakeLauncher` and a recording `FakePaneControl`; never a process): a
refusal per guard rule (SG §3: live home, path outside, scratch outside, exe not the fake); a refused
`vet.exe` in codex->claude touches no pane; dropping the backend mid-import persists nothing and ends
the thread; a transfer then `session_restart` before settle succeeds (N1) and a rail launch is refused
meanwhile; env for the spawned role equals SG §3.3 exactly (pure function test of `spawned_env`); inject
with the agent exited sends nothing and keeps the file; inject over 8 KiB keeps the file.

## 4. App: inject when idle (R-M4; React `src/App.tsx:562-584`)
`gpui/model/src/transfer.rs` gains `pub const INJECT_FIRST_DELAY: Duration = 800 ms`,
`INJECT_POLL: Duration = 400 ms`, `INJECT_CAP: Duration = 15 s`. `PaneOverlayStore::run_effect`
(`gpui/app/src/pane_overlay_store.rs`) replaces the `InjectHandoff` arm with
`self.inject_when_idle(project, worktree, cx)`:
```
spawn: elapsed = 800 ms; timer(800 ms)
loop {
  abandon (return) unless backend.current_project() is Some(p) with p.resolved_name == project
  if backend.sessions_list() has project/worktree with state == Idle { forget(backend.inject_handoff_summary(..)); return }
  if elapsed >= 15 s { return }          // quiet timeout: the handoff file is kept
  timer(400 ms); elapsed += 400 ms
}
```
Timers are `cx.background_executor().timer(..)` (tests: `cx.executor().advance_clock(..)`). It is the same
sequence as React's deadline (ticks at 0.8 s, 1.2 s ... 15.2 s). `sessions_list` is the active project's
rows (`WorktreeSession.project` is the resolved name). Tests in
`gpui/app/src/pane_overlay_store_tests.rs`: `inject_waits_800ms_before_the_first_read`,
`inject_fires_once_the_session_reads_idle`, `inject_gives_up_after_15s_without_injecting`,
`inject_is_abandoned_when_the_active_project_changed`. Departure: on the real backend there is no engine
idle, so a still-booting real Claude could be typed into; sandbox fakes buffer input; the human's
sign-off run checks a real CLI.

## 5. Stage 7 additions that touch #103 files (after rebasing onto #103)
- Launch by CLI (R-B4, N12): `Sessions::launch_steps` runs `<sb>\bin\<cli>.exe` for the worktree's registry
  CLI when the file exists, else `<sb>\bin\keitora-fake-agent.cmd`; refuses naming both files when neither
  exists. `SessionHost::run_agent(pane, exe, resume: Option<ResumeArg>)`; `ResumeArg` validates
  `[0-9A-Za-z-]{1,64}`; the arg is `resume <id>` for Codex and `--resume <id>` for Claude, read from the
  registry's persisted ids as `launch_for` does (`src-tauri/src/host.rs:1237`). New `classify_sandbox`
  arm: `pane run <pane> "<abs under bin>" (resume|--resume) <id>` (keeping #103's fixed `& exit`
  suffix); `LiveReadOnly` and `allow::classify` refuse it. The generic fake takes no resume arg. #103's
  tests expecting the generic launch (0103: `sessions/tests.rs:178`, `:371`) are updated.
- The `Holds` checks (SG §4), `SessionPanes` (SG §2.2) and `PaneIo` (SG §2.1).
- Real-only contract test `a_restart_after_a_transfer_runs_the_per_cli_fake_with_the_thread_id`: the
  fake records its argv in `<sb>\bin\codex.record`; asserts `resume mock-thread-1`.

## 6. Mock fixes (R-M5, `gpui/backend/src/mock.rs`)
- `cancel_transfer` (`:2566`) emits nothing (drop the `Cancelling` event); it only sets `cancelling`.
- `begin_transfer` (`:2455`) refusal text: `a transfer or switch is already in progress for this worktree`
  (still `BackendError::Failed`).
- The marker stays until `transfer_settled`: `MockTransfer` leaves `transfers` at its end but its key goes
  into a new `marked: HashSet<String>` when the end persisted; `transfer_worktree` refuses while `marked`
  holds the key; `transfer_settled` removes it (and records the action as today); a non-persisting end
  never marks.
- `inject_handoff_summary` answers `true` once after a Codex->Claude `Done` (a new `handoffs:
  HashSet<String>` filled in `step_transfers` when `to == Claude` and the end is `Done`), else `false`.
- `MOCK_THREAD` stays `mock-thread-1`. `TransferScript.steps` keeps seven phases; contract cases assert a
  subsequence (`Preflight .. Importing .. Persisting`) plus the outcome.
- `gpui/backend/src/mock_overlay_tests.rs` tests that assert the old refusal text (`:202`) or the old
  inject answer or the old cancel event are updated with these.

## 7. Contract cases (`gpui/backend/src/contract_flows.rs`, new; shared with drive and updates)
`pub struct FlowsSubject { pub backend: Arc<dyn Backend>, pub keep: Box<dyn Any>, pub codex: FakeCodexScript,
pub panes: FakePanes, pub finish_run: Box<dyn Fn(CliKind, i32)>, pub tick: Box<dyn Fn(Until)>,
pub seed_drive: Box<dyn Fn(&str, &str, &str, u32)> }` (`seed_drive` is `drive.md` §7);
`pub enum Until { Phase(TransferPhase), Settled, Steps(u32) }`; `FakeCodexScript { thread_id: String,
hold_at_importing: bool, release: Box<dyn Fn()> }`; `FakePanes` records typed lines and answers history.
`pub type MakeFlows<'a> = &'a dyn Fn() -> FlowsSubject;` `#[macro_export] macro_rules! flows_contract`
(`flows_contract!(make)`) expands one `#[test]` per case into `mod flows_contract`. It is gated like
`settings_contract` (`#[cfg(any(test, feature = "contract"))]` in `gpui/backend/src/lib.rs`).
- Mock: `mock_flows_contract` in `lib.rs` (`MockBackend::named("normal", ManualTimer)`; `tick` advances the
  timer).
- Real: `real_flows_contract` in `gpui/backend-real/src/real_tests.rs` over a sandbox, `FakeLauncher` whose
  `Script.on_import` blocks until `release` (the hold), and `FakePaneControl`; `tick` waits on events.
Transfer cases (each runs on the mock and the real backend):
`a_transfer_walks_its_phases_then_imports`, `a_cancel_mid_import_cancels_and_persists_nothing`,
`a_cancel_after_the_persist_is_a_no_op`, `a_second_transfer_is_refused_until_it_settles`,
`codex_to_claude_is_done_and_inject_types_once`, `inject_with_no_handoff_is_false`,
`inject_twice_is_true_then_false`, `a_handoff_that_is_never_injected_stays_injectable`,
`a_switch_ends_switched`. Compare `BackendError::message()`, not `to_string()` (`Display` prefixes
"failed: ").

## Assumptions
1. Counts in §1.3 are the recorded baseline; the 178 includes the stay list of 13 and the 35 harness tests.
2. `transfer/switch.rs`, `transfer/persist.rs` are my file names; N8 only fixes what moves.
3. Core's `transfer::registry::trail` and `trail_warn` keep their global form (banned in backend-real);
   core flow code calls `registry.trail_on(..)` instead.
4. `HANDOFF_SUBMIT_DELAY_MS` (60) moves to core with `inject`.
5. The mock's per-key `marked` set replaces nothing existing; `is_transferring` semantics (live, committed
   until settled) are Tauri's `transfer_registry` rules.
6. `current_project()` and `sessions_list()` describe the same active project in the real backend.
7. The Tauri `transfer_worktree` command keeps passing `app.emit("worktrees://changed", ())`.

## Open issues for the orchestrator
1. **Real `TransferOutcome::Fresh` and `Cancelled` through a contract.** The mock's script yields `Fresh`
   only on request; the real path needs a failing `Script` to reach it. The contract covers
   `Imported`/`Done`/`Switched`/`Cancelled` only; `Fresh` is covered by the `every_outcome_maps` and
   core flow tests.
2. **`persist_worktree_cli_at` and the registry lock in tests.** The core flow tests call
   `UserConfig::update_at` against a temp registry; if `live-path-guard` flags `keitora_home()` reads
   inside `update_at`, the tests need a lock-path override that I couldn't verify without a build.
3. **Stage 1a count if a `codex_env` test uses `codex_version`.** The 11 `codex_env` tests use the
   injectable `cached_version_with`; if any calls a stayed item, M1a is 47 minus that count.

### Orchestrator decisions (binding)
1. Accepted: the contract covers `Imported`, `Done`, `Switched` and `Cancelled`; `Fresh` is covered by `every_outcome_maps` and the core flow tests.
2. Verify at implementation. If `live-path-guard` trips inside `update_at` on a temp registry, the test passes an explicit lock path. A default-resolving path is never used.
3. Accepted: M1a is whatever moved, with the count named in the commit.

### Loss-check restorations (binding)
**Out of scope** (each recorded for the report as a follow-up):
- the transcript preview and the switch confirm (#97 departure 6);
- the diagnostics toast action (#97 departure 4);
- the strict Codex launch (`transfer=true`) on restart: the sandbox relaunch uses `ResumeArg` instead;
- the `pty://resume` notice;
- `codex_hooks.rs` (startup hook install, not part of the transfer).
