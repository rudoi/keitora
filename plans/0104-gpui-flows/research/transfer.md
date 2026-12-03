# Research: Claude <-> Codex transfer, end to end

Read-only map of the transfer feature so its Tauri-free logic can move into `crates/keitora-core`
(the #101/#102 pattern: move code + its tests, `src-tauri` re-exports and keeps only glue,
`EmitSink` in `crates/keitora-core/src/emit.rs:7`) and be wired into `gpui/backend-real`.
All citations are `path:line` at `330225a9`.

## 1. Files at a glance

| File | Lines | Tests | Role |
|---|---|---|---|
| `src-tauri/src/transfer.rs` | 6830 (code 1-3217, tests 3218-6830) | 128 | commands, both directions, app-server client, ledger, transcript lookup, persist |
| `src-tauri/src/transfer_registry.rs` | 1228 (tests 722+) | 32 | in-flight marker, cancel flag, diagnostics trail, home scrub |
| `src-tauri/src/transfer/fake_app_server.rs` | 299 | 0 (test helper) | in-process `codex app-server` stand-in (`#[cfg(test)] mod`, `transfer.rs:54-55`) |
| `src-tauri/src/agent_switch.rs` | 318 | 10 | `switch_worktree_cli` (non-transfer pairs) |
| `src-tauri/src/codex_env.rs` | 386 | 11 | resolve Codex exe / PATH / CODEX_HOME (already probe-injectable) |
| `src-tauri/src/codex_hooks.rs` | 436 | 14 | **not part of the transfer**: startup install of `.codex/hooks.json`; depends on `crate::hooks` (`codex_hooks.rs:29`). Leave it out of this move. |

Commands are registered in `src-tauri/src/host.rs:2548-2554` (`preview_claude_transfer`,
`transfer_worktree`, `switch_worktree_cli`, `inject_handoff_summary`, `cancel_transfer`,
`transfer_settled`, `transfer_diagnostics`); the registry is managed as the process global at
`host.rs:2324` (`TransferRegistry::global()`).

## 2. transfer.rs: pure vs coupled

### Pure (move verbatim, tests with them)
- Wire types: `ConfirmPreview` 130, `HandoffSummary` 145 (+`unavailable` 162), `TransferOutcome` 192,
  `TransferFailure` 217 (+`user_copy` 271, `details` 301), `SkipReason` 253, `TransferPhase` 261,
  `TransferProgress` 351, `ProgressPhase` 365. Protocol constants 65-124 (`IMPORT_DEADLINE` 71,
  `LEDGER_FILE` 88, `HANDOFF_PROMPT` 105, `HANDOFF_SCHEMA` 109, `UPGRADE_MSG` 102).
- Decisions: `preview_source_check` 399, `source_cli` 411, `is_transfer_pair` 422,
  `check_transfer_pair` 431, `resolve_project` 568, `changes_worktrees` 578, `outcome_for` 583,
  `resume_record_for` 596, `intent_label` 606, `outcome_trail` 616, `env_trail` 638,
  `progress_payload` 689, `commit_then_persist` 733 (needs only `TransferRegistry`),
  `is_active_writer_error` 682, `format_handoff_prompt` 1177, `persist_plan` 1861, `keeps_claude` 1854.
- Protocol: `ImportResult` 1216, `import_over` 1250 (generic over `AppServer<W: Write>`), `fail_with`
  1418, `result_from_req_err` 1456, `judge_completion` 1644, `judge_failures` 1687, `normalize` 1609,
  `migration_payload` 1883 (+ serde structs 1910-1950), `classify`/`Frame` 2560-2650, `StderrRing`
  2651, `pump_stderr`/`pump_stdout` 2720/2741, `HandshakeInfo` 2767, `AppServer::from_streams` 2820 and
  its request/notification loop 2854-3005.
- Ledger: `ledger_source_paths` 1952, `ledger_marks_for_paths` 1983, `ledger_pick` 2018,
  `ledger_snapshot` 2035, `ledger_lookup` 2052 (all take `codex_home: &Path` already).
- Transcript helpers (take a dir already): `claude_projects_dir_from` 2126, `claude_session_file_exists`
  2139, `claude_project_has_sessions` 2145, `encode_project_dir` 2160, `encoded_cwd_dir_name` 2171,
  `validate_jsonl_in_dir` 2195, `claude_jsonl_contained` 2243, `pick_jsonl` 2263, `selection_trail`
  2294, `session_id_from_jsonl` 2305, `build_preview` 2311, `first_user_line` 2336, `truncate_chars` 2365.
- Summary argv: `summary_args` 2392 (reads `CODEX_NO_UPDATE_CHECK` from
  `backend/herdr/agent.rs:27`; move that const or copy it), `summary_command` 2416.
- `persist_worktree_cli_at` 2530 (path-taking, already the `_at` pattern).

### Process spawning (Tauri-free, but launches real CLIs)
- `AppServer::spawn` 3032 (`codex app-server`, piped, process group on unix), `apply_codex_env` 3084,
  `teardown_child` 3098 (calls `crate::backend::platform::kill_group_kill` 3116),
  `kill_process_tree_windows` 3153 (`taskkill /T /F`), `run_bounded` 3163,
  `run_codex_handoff_summary` 2432 (`codex exec resume … --output-schema … -o …`),
  `run_claude_import_with` 1776, `release_server` 1817. Uses `configure_command` (=
  `keitora_core::procs::hide_window`, `backend/herdr/mod.rs:200`), `truncate_at_char_boundary`
  (`backend/herdr/mod.rs:1639`, 10 lines, copy) and `codex_command` (already core:
  `keitora_core::agent_updates::version::cli_command`, `transfer.rs:3149`).
- Only external dep to replace: `platform::kill_group_kill` (unix `killpg`), `platform::process_is_alive`
  (unix smoke tests only, `transfer.rs:6016`).

### Tauri / host coupled (stays as glue, or goes behind a seam)
- `#[tauri::command]`s: `preview_claude_transfer` 383, `transfer_worktree` 475, `inject_handoff_summary`
  1105, `cancel_transfer` 1134, `transfer_settled` 1147, `transfer_diagnostics` 1159.
- `off_runtime` 444 / `load_project` 453 (`tauri::async_runtime::spawn_blocking` 447,
  `UserConfig::load()` 459), `persist_under_gate` 310 (tokio `DispatchGate`, `dispatch.rs:47`),
  `with_recovery_lock` 543 (`RecoveryHandle::transfer_lock` 548), `TransferCtx` 553 (holds
  `&AppHandle`), `ProgressEmitter` 655 (`AppHandle::emit` 683), the two async directions
  `transfer_claude_to_codex` 769 and `transfer_codex_to_claude` 919 (orchestration over all of the
  above, `spawn_blocking` 796/957), `release_codex_session` 1007 / `release_session_with` 1014 and
  `record_resume` 754 (take `&dyn PtyBackend`).

### Home / session-path resolution (every one must become injectable)
| Where | What it reads |
|---|---|
| `transfer.rs:459` (`load_project`) and `:386` (preview) | `UserConfig::load()` = process registry |
| `transfer.rs:2122` `claude_projects_dir()` | `CLAUDE_CONFIG_DIR` env, else `dirs::home_dir()/.claude/projects` |
| `transfer.rs:2182` `claude_project_dir`, `:2188` `confirmed_claude_jsonl`, `:2223` `find_live_claude_jsonl` | via `claude_projects_dir()` |
| `transfer.rs:1759` `run_claude_import` | `ImportKnobs.home = dirs::home_dir()` for `jsonl_under_home_projects` 1830 (`$HOME/.claude/projects`) |
| `transfer.rs:2039` `ledger_snapshot` / `ledger_lookup` | `<codex_home>/external_agent_session_imports.json`; codex_home from `CodexEnv` or the `initialize` reply (1260s, `with_initialize_home`) |
| `transfer.rs:2484` `transfer_scratch_dir` | `std::env::temp_dir()/keitora-transfer` (schema/out scratch + handoff file) |
| `transfer.rs:2491` `handoff_summary_path` | `<scratch>/<proj>__<wt>__handoff.json` |
| `transfer.rs:2518` `persist_worktree_cli` | `keitora_tasks::user_config_path()` |
| `transfer.rs:1164` `transfer_diagnostics` | `dirs::home_dir()` for scrubbing |
| `codex_env.rs:96-109` `probe_codex_env_from_machine` | `resolve_provider_path` 101, `discover_cli_cached` 102, `base_spawn_path`, `CODEX_HOME` env 105, `dirs::home_dir()` 106 |
| `agent_switch.rs:99,166-175` | `resolve_provider_path`, `discover_cli_cached` |

Child env: `apply_codex_env` 3084 sets `PATH` and, only when the user set it, `CODEX_HOME`; the child
otherwise inherits the process `HOME`/`USERPROFILE`, and Codex reads `$HOME/.claude/projects` itself
(comment at 1827-1829).

### herdr / pane calls
| Call | Site | Purpose |
|---|---|---|
| `PtyBackend::terminated_keys` | `transfer.rs:536` (`refuse_terminated`), also `agent_switch.rs:93` | refuse a terminated session |
| `RecoveryHandle::transfer_lock` | `transfer.rs:548`, `agent_switch.rs:106` | hold the key out of recovery's resume queue |
| `list_sessions` -> `kill(key, gen)` -> poll `is_live` | `transfer.rs:1021`, `:1031`, `:1035` (5 s / 100 ms, 992-994) | release Codex's thread-store writer before summarizing; switch stops any live pane (`agent_switch.rs:110`) |
| `set_resume_record` | `transfer.rs:755` | resume-store row (`ResumeRecord`, `backend/mod.rs:324`) |
| `write_line(key, prompt, 60ms)` | `transfer.rs:1123` | inject the handoff summary (one line, `\r` submit) |
| `refresh_integration` | `agent_switch.rs:150` | herdr integration for a late-found provider |
| (no launch here) | — | the restart is the frontend's `pty_spawn(…, transfer=true)` -> `launch_for_spawn` `host.rs:1237` picks `LaunchPolicy::TransferStrict` for Codex; strict launch emits `pty://resume/<p>/<wt>` |

### Events emitted
| Event | Site | Payload |
|---|---|---|
| `transfer://progress` | `transfer.rs:683` | `TransferProgress {project, worktree, phase, message?, elapsedMs, deadlineMs}` (camelCase, phase snake_case) |
| `worktrees://changed` | `transfer.rs:523` (when `changes_worktrees`), `agent_switch.rs:157` | `()` |
| log lines `target: "transfer"` | `transfer_registry.rs:158-175, 414-430` | not an event |

## 3. transfer_registry.rs, agent_switch.rs, codex_env.rs

- **transfer_registry.rs** is already Tauri-free (deps: `serde`, `serde_json`, `log`, std). Pure state:
  `begin`/`begin_at` 215/225, `request_cancel` 267, `mark_committed(_at)` 291/295,
  `is_transferring(_at)` 310/314, `settle` 341, `last_trail` 398, `trail_on` 414, `TransferGuard` 436
  (drop releases unless committed), sanitize/redact 507-580, scrub 583-670, `render_diagnostics` 673,
  `diagnostics_text` 711. Every time method has an `_at(now)` twin. Only smell: free fns `trail` 481 /
  `trail_warn` 486 go through `TransferRegistry::global()` 207; in core, thread the registry instead
  (the import already takes a `TrailFn`, `transfer.rs:1226`). Users outside transfer:
  `dispatch.rs:34,693` (`is_transferring`), `drive.rs:60,1208`, `backend/mod.rs:331`
  (`LaunchTrailEntry.stage: TrailStage`), `backend/herdr/strict.rs`, `engine/tests.rs:749` — so
  `src-tauri` must re-export it at `crate::transfer_registry`.
- **agent_switch.rs**: pure `check_switch` 23, `SwitchPlan`/`switch_plan` 48/58 (but `SwitchPlan.resume:
  ResumeRecord` drags `ResumeRecord` along: move `ResumeRecord` to core and re-export from
  `crate::backend`). Command 75-162 is glue. Tests 181-318: 6 pure, 4 `FakeBackend`.
- **codex_env.rs**: already the seam shape (`CodexEnvProbe` 52, pure `resolve_codex_env` 69,
  `codex_home_dir` 131, `strict_pane_extra_env` 143); only `probe_codex_env_from_machine` 96 and the
  global `CODEX_VERSION_CACHE` 151-162 are machine-bound. Also used by `agent_updates/probe.rs:13-101`,
  `backend/herdr/strict.rs:478`, `hooks.rs:1047`, `transcript.rs:66` — re-export.
- Other users of transfer helpers that need re-exports: `backend/herdr/resume.rs:267-314`,
  `backend/herdr/mod.rs:7671`, `transcript.rs:65-350` (`claude_projects_dir`, `encoded_cwd_dir_name`,
  `claude_session_file_exists`, `claude_project_has_sessions`, `validate_jsonl_in_dir`,
  `claude_jsonl_contained`, `pick_jsonl`), `drive.rs:785` (`persist_worktree_cli`), `drive.rs:1143`
  (`is_transfer_pair`).

## 4. Phase machine: Tauri/React vs GPUI

The backend has no phase machine of its own: it is a single blocking call that emits advisory progress
and returns a `TransferOutcome`. The state machine lives in the UI.

| Concern | React | GPUI |
|---|---|---|
| Machine | `src/lib/transferPhase.ts:144` `transferReducer` (map, events 52-69, effects 73-82) | `gpui/model/src/transfer.rs:212` `transfer_reduce`, line-for-line port; 50 tests in `transfer/tests.rs` |
| Controller + backstop | `createTransferController` `transferPhase.ts:453` (120 s, `:14`) | `PaneOverlayStore::dispatch`/`sync_backstops` `gpui/app/src/pane_overlay_store.rs:246/264` (`RESTARTING_BACKSTOP` model `:64`) |
| Start | rail -> `transferWorktree` `src/lib/ipc.ts:1287` (with confirmed `jsonl` from `preview_claude_transfer` `ipc.ts:1218`) | `PaneOverlayStore::begin` 189 -> `start` 487 `transfer_worktree(…, None)` (no preview: parity.md item 6) |
| Progress | `listen("transfer://progress")` `ipc.ts:1335` | `Event::TransferProgress` `gpui/backend/src/backend.rs:128`, handled `pane_overlay_store.rs:124-146` |
| Restart effect | `bumpRestartNonce(…, "transfer")` `src/App.tsx:633` -> `pty_spawn(…, transfer=true)` | `Backend::session_restart(p, w, fresh)` `pane_overlay_store.rs:300` — **no transfer flag**, so no strict launch |
| Inject effect | `injectHandoffWhenIdle` `App.tsx:562-584`: wait 800 ms, poll until session `idle` (15 s cap), then `inject_handoff_summary` | `inject_handoff_summary` called **immediately** on the effect `pane_overlay_store.rs:313-316` |
| Settle | `transfer_settled` `ipc.ts:1325` | `transfer_settled` `pane_overlay_store.rs:320-323` |
| Cancel | `cancel_transfer` `ipc.ts:1320` | `cancel` 231-241 (only when the reducer accepts) |
| Resume notice | `pty://resume` -> `resume_notice` | reducer handles `ResumeNotice` but nothing emits it (proposal.md "Out") |
| Diagnostics | toast action `transfer_diagnostics` | not wired (plain toasts) |
| Wire | `TransferOutcome.fresh` has `reason` + `reasonText` | model `Fresh { reason_text }` only (`model/src/transfer.rs:53-59`); serde ignores the extra `reason`, so a JSON round trip of the core type maps cleanly. `TransferProgress` matches field for field. |

`ProgressPhase` (`transfer.rs:365`) == model `TransferPhase` (`model/src/transfer.rs:21`), same 8
snake_case variants.

## 5. GPUI seams (from plans/0097-gpui-pane-overlays)

- Trait block "Pane overlays", `gpui/backend/src/backend.rs:430-459`: `transfer_worktree(p, w, to,
  jsonl: Option<String>) -> TransferOutcome` 437, `switch_worktree_cli(p, w, to) -> TransferOutcome`
  446, `cancel_transfer` 454, `transfer_settled` 456, `inject_handoff_summary -> bool` 459. No
  `preview_claude_transfer` or `transfer_diagnostics` method yet (both "Out" in 0097 proposal 155-162).
- Events the overlay uses: `TransferProgress` (backend.rs:128); `WorktreesChanged` re-reads the
  worktree's CLI after a persist (mock pushes it at `mock.rs:2563`).
- MockBackend: `TransferScript` `mock.rs:438` (+`default_for` 456: import walks 7 phases -> `Imported
  {MOCK_THREAD}`, handoff -> `Done` after 8 steps, switch -> `Switched` after 2), `MockTransfer` 491,
  registration with the "already running" refusal ~2450-2490, `step_transfers` 2493-2550 (cancelling ->
  `Cancelled`; success persists CLI via `persist_cli` 2553), `cancel_transfer` 2566 (Codex-bound and
  not yet persisted only; emits a `Cancelling` progress), trait impls 4083-4140 (`transfer_settled` is
  only recorded, `inject_handoff_summary` answers `Ok(true)`), test hook `set_transfer_script` 3239.
  16 tests in `gpui/backend/src/mock_overlay_tests.rs` (phases 63, persists 111, handoff 124, switch
  138, second refused 202, fail_next 216, dropped reply 255/356, …).
- RealBackend today: all five are `not_yet(…)` (`gpui/backend-real/src/real.rs:995-1024`, helper 364);
  `session_restart` is `not_yet` too (784), and every herdr action is `no_private_server` (340-347): no
  herdr server runs on the real backend until #103.
- Existing sandbox plumbing to reuse: `Tools::{Sandbox{bin,user_home,keitora_home}, Live}`
  (`gpui/backend-real/src/settings.rs:55-101`: `codex_home()` 72, `user_home()` 83, `discover()` 92
  restricted to the sandbox `bin`), `Sandbox::user_home/bin/registry`
  (`gpui/backend-real/src/sandbox.rs:124-148`), `LiveHomes::check` 92, and the clippy ban on
  `dirs::home_dir`, `UserConfig::load`, `user_config_path` (`gpui/backend-real/clippy.toml`).

## 6. Tests in src-tauri

Total transfer-related: **181** (transfer.rs 128, registry 32, agent_switch 10, codex_env 11).

Move to core unchanged (or with an import rewrite only):
- transfer_registry.rs: all 32.
- codex_env.rs: all 11 (the version-cache tests use the injectable `cached_version_with`).
- transfer.rs pure: failure copy / wire shape 3263-3334, pair checks 3425-3452, ledger 3547-3757 (10,
  tempdir), migration 3762, encoding 3782-3879 (4, tempdir), writer markers 3905/4023, summary argv
  3919-4003 (3; 3919 builds a `CodexEnv`), classify 4037-4115 (6), stderr ring 4138-4183 (4), fixtures
  4464, judge 4543, normalize 4671, req-err 4686, persist plan 4793/4824, pick/validate jsonl 4875-4955
  (6), home-projects 4983-5005 (3), transcript text 6141-6213 (8), commit_then_persist 6408-6461 (4),
  resolve_project 6339/6349, outcome/resume/trail/progress/env 6485-6613 (7), `persist_worktree_cli_at`
  6653-6796 (5, tempdir registry), `handoff_summary_path` 6475 (writes `temp_dir`; fine once the
  scratch dir is injectable).
- App-server harness: 35 (`thin_harness_*`, `import_over_*`, `closed_stdout_*`) over
  `fake_app_server.rs` — move both together; they spawn nothing.

Need a rewrite or stay:
- `a_transfer_holds_its_session_out_of_recovery_until_it_returns` 3401 (`RecoveryHandle`,
  `tauri::async_runtime::block_on`) — stays (glue).
- `a_terminated_session_is_refused_before_anything_changes` 3468, `release_codex_session_*` 6261-6309
  (4), agent_switch's 4 (`FakeBackend`) — move once release/refuse go through a core `PaneControl`
  trait with a recording fake; else stay.
- `persist_under_gate_*` 6379/6392 (tokio gate, `tauri::async_runtime`) — stay.
- `claude_projects_dir_honours_claude_config_dir` 3837 sets a process env var under a lock — becomes
  pure once the env value is injected (`claude_projects_dir_from` already is, 3813).
- `transfer_code_never_resolves_the_active_project` 6362 greps its own source file: rewrite against
  the new file (and keep it in core: the GPUI backend must not resolve the active project either).
- `real_spawn_smoke_windows` 5932 / `_unix` 6027-6095 (4): spawn a fake codex script (powershell / sh)
  in a tempdir — portable to core, but they are real process spawns; keep `#[cfg]`s and the
  `process_is_alive` helper (move `platform` bits or copy).

## 7. Recommended minimal move

### Module: `keitora_core::transfer`
```
crates/keitora-core/src/transfer/
  mod.rs        wire types, pairs, outcome/persist-plan decisions, progress payload,
                event name consts (TRANSFER_PROGRESS = "transfer://progress")
  registry.rs   transfer_registry.rs verbatim (trail via &TransferRegistry, global() kept for Tauri)
  codex_env.rs  codex_env.rs minus probe_codex_env_from_machine (stays in src-tauri)
  app_server.rs JSON-RPC client, classify, StderrRing, spawn/teardown, run_bounded
  import.rs     import_over, judge_*, ledger_*, migration payload, run_claude_import_with
  transcript.rs claude dir/encoding/pick/validate/preview helpers
  handoff.rs    HandoffSummary, summary argv/command, run_codex_handoff_summary, format_handoff_prompt,
                handoff file write/read/take
  flow.rs       sync orchestration: claude_to_codex(), codex_to_claude(), switch(), inject()
  fake_app_server.rs (cfg(test) or feature test-support)
```

### Seams to inject
```rust
pub struct TransferHome {            // every path the flow touches
    pub registry: PathBuf,           // persist_worktree_cli_at + UserConfig::load_from
    pub claude_projects: PathBuf,    // CLAUDE_CONFIG_DIR/projects or <user_home>/.claude/projects
    pub user_home: Option<PathBuf>,  // jsonl_under_home_projects + child HOME/USERPROFILE
    pub scratch: PathBuf,            // schema/out + handoff file (today temp_dir/keitora-transfer)
}
pub trait PaneControl: Send + Sync { // the five PtyBackend calls the flow makes
    fn is_terminated(&self, key: &SessionKey) -> bool;
    fn live_gen(&self, key: &SessionKey) -> Result<Option<u64>, String>;  // list_sessions
    fn kill(&self, key: &SessionKey, gen: u64) -> Result<(), String>;
    fn is_live(&self, key: &SessionKey) -> bool;
    fn write_line(&self, key: &SessionKey, text: &str, submit_delay_ms: u32) -> Result<(), String>;
    fn set_resume_record(&self, key: &SessionKey, rec: ResumeRecord) -> Result<(), String>;
}
```
- **Codex env**: the host passes a resolved `CodexEnvProbe` (already a struct of values + a discover
  closure); core never calls `discover_cli_cached`/`dirs`. Add an `extra_env: Vec<(String, OsString)>`
  to `CodexEnv` (or to the spawn) so a sandbox host can force `CODEX_HOME`, `HOME`/`USERPROFILE`.
- **Progress**: `&dyn EmitSink` (`transfer://progress` + `worktrees://changed`, `Value` payloads;
  `ProgressEmitter` becomes core over `EmitSink` + `guard.elapsed_ms()`).
- **Clock**: keep `Instant` + the existing knobs (`ImportKnobs` 1769, `release_session_with`
  timeout/poll, registry `_at`); pass `ImportKnobs`/timeouts in a `TransferTimings` struct.
- **Process launcher**: keep `std::process::Command` in core (tests already use fake scripts); the
  sandbox restricts *which* exe via the probe. A full `Spawner` trait is not needed for v1.
- **Commit gate + recovery hold**: core's flow takes `persist_gate: &dyn Fn(&mut dyn FnMut())` (or
  simply returns before the persist so the host runs `commit_then_persist` under its gate). Recovery's
  `transfer_lock` stays host-side (wrap the whole core call), as does `refresh_integration`.

### Stays in src-tauri (glue)
The 7 commands, `off_runtime`, `load_project` (now `UserConfig::load` -> `TransferHome` with
`user_config_path()`), `persist_under_gate` with `DispatchGate`, `with_recovery_lock`, an `impl
PaneControl for dyn PtyBackend` adapter, `AppSink`, `probe_codex_env_from_machine`, `discover_target`,
`launch_for_spawn`/strict launch, and re-exports at `crate::transfer`, `crate::transfer_registry`,
`crate::codex_env`, `crate::backend::ResumeRecord`.

### Estimate
Code moved ~2,750 lines (transfer.rs ~2,500 of 3,217 non-test, registry ~720, codex_env ~150 net of the
machine probe, agent_switch pure ~60) and tests ~3,900 (transfer.rs ~3,300, registry ~500, codex_env
~200, fake server 299). Glue left in src-tauri ~400 lines. New code: `TransferHome`, `PaneControl`
+ recording fake, `flow.rs` (~250, reshaped from the async bodies at 769-909 and 919-989), ~20 new tests.

### GPUI wiring (RealBackend)
- `transfer_worktree`/`switch_worktree_cli` on the `Worker` thread (blocking), with a per-backend
  `TransferRegistry::new()` (not the global), `EmitSink` bridge mapping `transfer://progress` ->
  `Event::TransferProgress` (serde round trip into the model type) and `worktrees://changed` ->
  `WorktreesChanged`. `cancel_transfer`/`transfer_settled` -> registry calls (cheap, can bypass the
  worker so a cancel is not queued behind the import). Optionally add `preview_claude_transfer` and
  `transfer_diagnostics` to the trait (0097 deferred both).
- Until #103 there is no `PaneControl`: a `NoPanes` impl (`is_terminated=false`, `live_gen=None`,
  `write_line=Err(Unavailable)`) makes Claude->Codex import + persist work and Codex->Claude summary
  + persist work; `inject_handoff_summary` stays `Unavailable`, and `session_restart` (the overlay's
  Restart effect) is still `not_yet`, so the overlay will end on the restart's error toast.
- App fixes owed regardless: pass a `transfer` flag through `Backend::session_restart` (strict launch,
  `host.rs:1237`), and make `InjectHandoff` wait for the restarted session to report idle (React
  `App.tsx:562-584`) instead of firing at once (`pane_overlay_store.rs:313`).

### Sandbox refusal
Build `TransferHome` from `Home` only: sandbox -> `claude_projects = user_home/.claude/projects`,
`user_home = Sandbox::user_home()`, `scratch = root/transfer`, registry = `Home.registry`, probe
`configured`/`discover` from `Tools::Sandbox` (`settings.rs:92`, sandbox `bin` only, never `PATH`),
`env_codex_home = Some(user_home/.codex)`, `home_dir = Some(user_home)`. Then a guard in RealBackend
before every call: refuse unless `cwd`, `jsonl` (canonical), the chosen codex exe and `CODEX_HOME` all
lie under the sandbox root (reuse `sandbox::inside` / `LiveHomes::check`), and refuse an exe resolved
as `BareName` (it would hit `PATH`). Spawn the child with `HOME`/`USERPROFILE`/`CODEX_HOME` forced to
the sandbox user home so the real `codex app-server` (if ever used) reads only sandbox transcripts.
For tests and demos, install a **fake codex** into `sandbox/bin` (the `fake_codex.cmd`+`.ps1` / sh
scripts from `transfer.rs:5932-6040`, or a tiny Rust bin built from `fake_app_server.rs`) that speaks
initialize / import / completion and `exec resume -o <out>`.

### Risks
- **Codex app-server protocol** is reproduced verbatim from one Codex version (header 27-30); moving
  must not reorder `Migration` fields (1883-1950, serde order matters) or touch the `-32601` path.
  The 35 harness tests pin it; move them first, unchanged.
- **Real CLI launches**: `spawn` and `run_bounded` start `codex` (and `taskkill`/`killpg` trees). In
  core they must stay unreachable from tests except via fake scripts; GPUI must never resolve a live
  `codex` without `--live-home`.
- **`$HOME` leak**: Codex reads `$HOME/.claude/projects` and `~/.codex` from the child's env, not from
  our paths; without the forced child env a sandbox import would read the user's live transcripts and
  write the live ledger.
- **Process globals**: `TransferRegistry::global()` + free `trail()`; `HANDOFF_SCRATCH_SEQ` 2383;
  `CODEX_VERSION_CACHE`; `CLAUDE_CONFIG_DIR` env. Inject or instance-scope each in core.
- **Kill semantics**: `release_session_with` kills by generation and polls the live set; on the GPUI
  isolated herdr this needs #103's session list and exit push to be real.
- **Drive swap**: `drive://swap` (`drive.rs:88,715,2431`) asks the window to run this same transfer
  flow; the GPUI `Report` effect is ignored today (`pane_overlay_store.rs:325`). Covered by the drive
  research, but it shares `flow.rs`.
