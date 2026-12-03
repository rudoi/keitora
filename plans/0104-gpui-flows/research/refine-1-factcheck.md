# Refine 1: fact-check of proposal.md against the code at HEAD (c71d07d9)

Read-only. Checked `proposal.md` and `research/{transfer,drive,agent-updates}.md` against the
tree, plus branch `llm/andrew/keitora/0103-gpui-real-terminals` (called #103 below).
Paths are repo-relative. Verdicts: correct / partly / wrong.

## A. Blockers (the plan as written does not work, or a stated guarantee is false)

1. **Claim:** an update run is typed into a #103 sandbox pane, and `PaneIo`/`SandboxServer` can carry it
   (Seams 4-5, Agent updates "A run never executes on this machine").
   **Verdict:** wrong for real sandbox panes; works only over `FakePane`.
   **Evidence:** #103 `gpui/terminal/src/sandbox_server.rs:79-86` sets `cmd.exe` as every pane's
   `default_shell`; pane env is exactly `PANE_ENV_KEYS` (`:64`), so no other shell can be chosen.
   `ShellFamily::classify` (`crates/keitora-core/src/agent_updates/model.rs:366-380`) returns `None` for
   `cmd`, and `pane_shell_family` (`src-tauri/src/agent_updates/mod.rs:96-108`) then refuses ("which
   Keitora can't run the update in"). If `shell_name` returns `None` the fallback is PowerShell on Windows
   (`model.rs:383`), whose line (`$LASTEXITCODE = 1; & npm.cmd ...`) cannot run in cmd.exe, so the sentinel
   never shows and the watch ends in a 15 min `TimedOut`.
   **Correction:** state that on a #103 pane the run is refused (or add a `ShellFamily::Cmd` renderer
   with its own sentinel, which is new core logic and tests). Do not promise an end-to-end run; the
   contract only proves the fake. Also say that the typed line executes for real in the sandbox pane
   (`npm install -g` via whatever `npm` the line names): "never executes on this machine" holds only if
   the sandbox's `npm`/CLI paths are dummies, so the guard must check the typed command's exe is under
   `<sandbox>/bin` or `<sandbox>/npm`.

2. **Claim:** `PaneIo { send_text, send_keys, read, shell_name }` is implemented "through three new
   `SandboxServer` methods" with `classify_sandbox` shapes (Seam 5).
   **Verdict:** partly. Count is off, and the existing allowlist is much narrower than implied.
   **Evidence:** #103 `SandboxCall` (`sandbox_server.rs:374-390`) has Status, List, Close, Create, `Run {pane,
   typed}` and Stop. `Run` accepts only a quoted absolute path under `<sandbox>\bin` with no cmd
   metacharacter (`quoted()`, `check_agent_path` `:490-518`; `AGENT_METACHARS` `:66` bans `"%^&|<>!()`).
   Neither the update line nor a handoff prompt can pass it. Four operations need new shapes
   (text, keys, read, process-info), not three; `pane read` is not in the sandbox allowlist either
   (only in the general `allow.rs`, which the doc comment says refuses the new shapes).
   **Correction:** list four new shapes and write each one's argument grammar. Free text typed into a
   pane is a new capability (an arbitrary shell line); name the ownership check plus a content rule
   (no CR/LF except the final submit) in the proposal.

3. **Claim:** GPUI `UpdatePane` is "over `PaneIo`" (Seam 4).
   **Verdict:** wrong as stated. `UpdatePane` needs `open(cwd)` and `kill`, but `PaneIo` has neither.
   **Evidence:** `SessionHost` (#103 `gpui/backend-real/src/sessions/host.rs`) owns `create(cwd, env)` and
   `close(pane)`. The reserved `SessionKey::agent_update()` pane is not in `SessionMap` (reserved keys are
   dropped by `sessions_of`, `model.rs:624`), so nothing tracks its pane id or generation.
   **Correction:** the GPUI impl is over `SessionHost` + `PaneIo`, and must keep its own
   `Mutex<Option<HostPane>>` plus a generation counter for `open -> u64`, `type_line(gen)`, `kill(gen)`.

4. **Claim:** `PaneControl::set_resume_record` on GPUI is "over `PaneIo` + #103's `SessionMap`/flags".
   **Verdict:** wrong; neither has a resume store.
   **Evidence:** Tauri writes `ResumeStore::replace/clear` (`src-tauri/src/backend/herdr/mod.rs:3077-3092`,
   `backend/herdr/resume.rs:30`). #103 keeps only `Flag{live, terminated}` (`sessions/flags.rs`) and
   launches one fixed agent path with no args (`sessions/mod.rs:388`, `run_agent(&pane, &self.paths.agent)`;
   the allowlist cannot type `resume <id>`). So a transfer's `ResumeRecord::Codex{thread_id}` can never
   influence a restart there.
   **Correction:** make the GPUI `set_resume_record` an explicit no-op (documented), or write the
   sandbox DB's `resume_sessions` row via `LocalStore::resume_observe` (nothing reads it yet). Say the
   restarted sandbox session starts fresh either way.

5. **Claim:** `persist: &dyn Fn(&mut dyn FnMut() -> Result<..>) -> Result<..>` lets Tauri keep
   `persist_under_gate` "in today's order" (Flow).
   **Verdict:** wrong as typed.
   **Evidence:** `persist_under_gate` (`src-tauri/src/transfer.rs:709-716`) is `async`, takes
   `impl FnOnce() -> R + Send + 'static`, and runs it through `off_runtime` = `spawn_blocking`. A borrowed
   `&mut dyn FnMut` from core's stack is neither `'static` nor `Send`. The core flow also runs inside
   one `spawn_blocking`, so the host's gate must be taken synchronously.
   **Correction:** Tauri's persist hook should do `gate.0.blocking_lock()` (tokio `sync` is already
   enabled) and run the closure inline on the calling blocking thread, with `with_recovery_lock` held by the
   outer async wrapper. Keep `persist_under_gate` for the unchanged callers (drive/dispatch).

6. **Claim:** moved transfer code needs only `TransferHome`, `PaneControl`, `CodexLauncher`.
   **Verdict:** partly; four more hidden host dependencies block a move to core (full list in section C).
   `codex_version` (process-global cache) and `discover_target` (machine discovery) and
   `refresh_integration` (herdr) are called from inside the flow bodies. See C1-C6.

## B. Drive findings

7. **Claim:** move `drive_views`, `release_in`/`take_over_in`/`pause_in` "with their 4 DB tests (2502, 2533,
   2551, 2572)".
   **Verdict:** wrong (3, not 4, and they need re-making).
   **Evidence:** `src-tauri/src/drive_tests.rs:2502, 2533, 2551` are the DB tests. `:2572`
   `event_payloads_use_snake_case_keys` serialises `DriveSwapEvent`/`DriveRestartEvent`, which stay in
   `src-tauri` (request-runner types; Out of scope). The three DB tests call `fixture()` (`:113`), the full
   `Fx` over `FakeBackend`, `SessionEngine` and `tempfile`, via `fx.store()`/`fx.prompt()`.
   **Correction:** "3 tests, rewritten over a bare temp `LocalStore`; the payload test stays". The same
   error is in `research/drive.md` section 4.

8. **Claim:** mock divergences 1-3 (take over keeps binding; undriven take over `Ok(0)`; undriven
   release/pause `Failed("@x isn't driven")`).
   **Verdict:** correct.
   **Evidence:** `drive_store.rs:418-421, 431-434, 454-458`; `Error::Conflict` Display is the bare text
   (`keitora-tasks/src/lib.rs:117`). Mock: take over -> `end_drive` (`gpui/backend/src/mock.rs:3676-3685`,
   removes the binding), undriven -> `NotFound` (`mock.rs:1198-1206`). Detail: the mock's `Failed` text
   must be exactly `@x isn't driven`, and `BackendError::Display` prefixes "failed: " so a contract must compare
   `message()`, not `to_string()`.

9. **Claim:** `drives_list` is one of the "`not_yet` stubs".
   **Verdict:** partly. It is `empty()` (`gpui/backend-real/src/real.rs:748-750`), not `not_yet`. Only the three
   actions are `not_yet(DRIVING)` (`:789-797`).
   **Correction:** also update `real_tests.rs:98` (`drives_list("proj-core")` asserted empty).

10. **Claim:** `LocalStore::drives_revision()` over "rows, max rowid and `SUM(paused)`" for `drives` +
    `drive_prompts` (Drive refresh).
    **Verdict:** partly. The need is real but the formula is weak.
    **Evidence:** `session_revision` (`keitora-tasks/src/local_store.rs:380-392`) already folds driver,
    pending flag and newest prompt id per worktree row, so bind/release/new prompt already move
    `SessionsChanged`. What it misses is `paused`, `forced_from`, `awaiting_turn`, `escalate_after_s` and
    worktrees with no `worktree_sessions` row. `drives` is `driven TEXT PRIMARY KEY` with no AUTOINCREMENT
    (`drive.rs:82-91`), so `MAX(rowid)` is reused after delete + insert: release A, bind B gives the same
    count/max/paused (ABA).
    **Correction:** use `group_concat(driven||driver||paused||forced_from||awaiting_turn||escalate_after_s)`
    over `drives` ordered by `driven`, plus `COUNT/MAX(id)` of `drive_prompts` (AUTOINCREMENT, safe), guarded
    by `drive_tables_exist` like `session_revision`.

11. **Claim:** poll "emits `DrivesChanged{project}` for each moved DB".
    **Verdict:** partly; the plumbing is missing.
    **Evidence:** `poll.rs` keys revisions by DB path (`DbRevisions`, `Moved` are global booleans) and
    `State::task_dbs()` (`real.rs:192-200`) returns paths only, no project name. `Event::DrivesChanged`
    needs the resolved name (the store reads `Read::Drives(project)`, `gpui/app/src/store.rs:278`).
    **Correction:** make `task_dbs` return `(resolved_name, db)` and `Moved` carry a set of names.
    Confirmed correct: `SessionsChanged` does not refetch drives (`store.rs:272`); `poll.rs` reads two revisions.

12. **Claim:** drive actions open the DB writable "only through the flow guard (by resolved name)".
    **Verdict:** correct in intent; the reusable guard is not reusable.
    **Evidence:** `writable_store` (`gpui/backend-real/src/tasks.rs:86-106`) is active-project only and opens
    a `SqliteBackend`; drive methods live on `LocalStore` (`drive_store.rs:210`, `impl LocalStore`).
    `clippy.toml` bans `keitora_tasks::LocalStore::open` and `SqliteBackend::open` (creating/migrating
    openers), so the new opener needs its own `#[allow(clippy::disallowed_methods)]` after the
    `inside(root, db)` check, as `tasks.rs:102` and `sandbox.rs:306,373` do.
    Also: Tauri's `drives_list` falls back to the creating `LocalStore::open` (`drive.rs:2646-2650`).
    Keep that fallback in `src-tauri`; core's `drives_at` must take `&LocalStore` or a path and never
    create. Prefer `open_task_db` (`real.rs:421`, returns `None` if absent).

13. **Claim:** "a wire-parity test against `keitora_ui_model::DriveView`" in core.
    **Verdict:** partly: `keitora-ui-model` has no dependency on core (`gpui/model/Cargo.toml`), so a core
    dev-dependency is acyclic but ties core to a GPUI crate.
    **Correction:** put the parity test in `gpui/backend-real` (depends on both).
    Round trip itself: correct. Core `DriveView`/`PendingPromptView` serialise snake_case, no rename
    (`drive.rs:2547-2567`), matching the model (`gpui/model/src/types.rs:350-372`). `kind` String ->
    `PromptKind` is safe (DB `CHECK(kind IN ('permission','question'))`, `drive.rs:101`);
    `escalate_after_s` i64 -> u64 is safe (`CHECK BETWEEN 1 AND 540`).

14. Other drive facts: `drives_list` + three actions are the Backend methods (`backend.rs:223, 293-295`):
    correct. `Event::DrivesChanged{project}` exists (`backend.rs:105`): correct. "`src-tauri` keeps `project_config`
    and the four command wrappers": correct (`drive.rs:2605, 2644-2670`). Line range "(2544-2640)": correct
    to within 3 lines. "dr §1.1 1624-2500" runner range: correct.

## C. Transfer: hidden dependencies of the "pure" items

Grepped `src-tauri/src/transfer.rs` lines 1-3217 (code) for `crate::`, `tauri`, `dirs::`, `tokio`.
Everything below is a dependency of an item the proposal moves, not of the glue it leaves.

| # | Item (line) | Hidden dependency | Blocks move? | Fix |
|---|---|---|---|---|
| C1 | `AppServer::spawn` 3032, `run_bounded` 3163, `run_codex_handoff_summary` 2432, `AppServer` teardown | `crate::backend::herdr::configure_command` (`herdr/mod.rs:200`) is a wrapper over `keitora_core::procs::hide_window` | no | call `procs::hide_window` directly |
| C2 | `AppServer::run`/`pump_stderr` 2679 | `crate::backend::herdr::truncate_at_char_boundary` (`herdr/mod.rs:1639`) | no | copy 10 lines into core (as research says) |
| C3 | `teardown_child` 3098 (unix arm 3116) | `crate::backend::platform::kill_group_kill` (`nix::signal::killpg`, `platform.rs:35`) | yes on unix | core has no `nix`; add `[target.'cfg(unix)'.dependencies] nix` to `keitora-core/Cargo.toml` (src-tauri has it). Windows arm needs nothing (`taskkill`). This unix code cannot be compiled on this machine. |
| C4 | test at `transfer.rs:6016` | `crate::backend::platform::process_is_alive`, `#[cfg(test)]`; Windows impl needs `windows` feature `Win32_System_Threading` (`src-tauri/Cargo.toml`); core enables only Foundation + SystemInformation | tests only | add the feature to core, or copy a small helper |
| C5 | `summary_args` 2392 | `crate::backend::herdr::agent::CODEX_NO_UPDATE_CHECK` (`agent.rs:27`) | no | move the const to core, re-export from `herdr::agent` |
| C6 | `run_claude_import` 1742-1763 | `dirs::home_dir()` at 1759 (`ImportKnobs.home`) | yes: core has no `dirs` | take `home: Option<PathBuf>` from `TransferHome.user_home`; do not add `dirs` to core |
| C7 | `claude_projects_dir` 2121-2123 | `dirs::home_dir()` + `CLAUDE_CONFIG_DIR` env | yes | replaced by `TransferHome.claude_projects`; keep a resolver in `src-tauri`, and re-export it for `transcript.rs:65`, `backend/herdr/resume.rs:267` |
| C8 | `transfer_scratch_dir` 2483, `handoff_summary_path` 2491, `write/read/take_handoff_summary` | `std::env::temp_dir()` | no | thread `TransferHome.scratch`; `HANDOFF_SCRATCH_SEQ` 2383 static stays process-global (harmless) |
| C9 | `persist_worktree_cli` 2518-2527 | `keitora_tasks::user_config_path()` (guarded resolver) | no | only move `_at` (2530); the wrapper stays in Tauri |
| C10 | `transfer_claude_to_codex` 814, `transfer_codex_to_claude` 961 | `crate::codex_env::codex_version` = process-global `CODEX_VERSION_CACHE` + a real `codex --version` spawn (`codex_env.rs:151-165`) | yes (not in the proposal's seams) | add `version: Option<String>` (or a `&dyn Fn(&CodexEnv)->Option<String>`) to the launcher/home seam; GPUI passes the probe over the sandbox exe. The proposed `keitora-fake-codex` must answer `--version`, or `None` is accepted. `codex_env.rs`'s global cache stays in Tauri (the proposal's "minus its version cache" is right but the caller must be rewired). |
| C11 | `probe_codex_env_from_machine` 96-109 | `resolve_provider_path`, `discover_cli_cached` (banned in backend-real clippy), `dirs::home_dir`, `CODEX_HOME` env | stays | correct in the proposal; GPUI builds `CodexEnvProbe` from `Tools::Sandbox::discover` (`settings.rs:92-105`, currently private `fn discover`/`user_home`/`codex_home`: make `pub(crate)`) |
| C12 | `agent_switch::switch_worktree_cli` 75-162 | `discover_target` -> `discover_cli_cached` (`:166-175`), `resolve_provider_path`; `refresh_integration()` (herdr) when `integration_on_switch`; `with_recovery_lock`; `refuse_terminated` (`PtyBackend::terminated_keys`) | yes for a core `switch` | `flow::switch` takes `target_available: bool` computed by the host and an `after_persist` hook for `refresh_integration`; `PaneControl::is_terminated` covers `refuse_terminated` |
| C13 | `fake_app_server.rs:188` | `super::EXTERNAL_AGENT_IMPORT_COMPLETED` (private `const`, `transfer.rs:65`) | no | make it `pub(super)` when both move |
| C14 | `commit_then_persist` 733, `persist_plan` 1861, `outcome_for` 582, `resume_record_for` 595 | `ResumeRecord` (`backend/mod.rs:324`), `TrailStage` (registry) | no | move `ResumeRecord` and the registry first (as the proposal says), re-export `crate::backend::ResumeRecord` |
| C15 | `ProgressEmitter` 655, `TransferCtx` 553 | `tauri::AppHandle`, `State<..>`, `DispatchGate`, `SharedBackend`, `RecoveryHandle` | stays | as proposal |

Confirmed pure (no `crate::`/tauri/dirs): wire types 130-365, `outcome_for`, `judge_*`, `import_over`,
`classify`/`Frame`/`StderrRing`, `migration_payload`, ledger fns (all take `codex_home: &Path`), the
transcript helpers 2126-2365 except `claude_projects_dir`, `format_handoff_prompt`.
`transfer_registry.rs` (only std/serde/serde_json, no `crate::`), `codex_env.rs` (only `keitora_tasks` + `dirs` at
`:106`) and `fake_app_server.rs` (std + serde_json + the `super::` const) are clean.

**keitora-core vs src-tauri crates** (`crates/keitora-core/Cargo.toml` vs `src-tauri/Cargo.toml`):
- core has `chrono`, `log`, `semver`, `serde`, `serde_json`, `keitora-tasks`, `rand`, dev `tempfile`: enough for
  the transfer code (the only `chrono::` use is `transfer.rs:2319`).
- core lacks `dirs` (not needed after C6-C8), `tokio` (no transfer code outside the glue uses it), `nix` (needed, C3),
  `windows` `Win32_System_Threading` (tests, C4), `dunce`/`base64` (unused by transfer).
- `tempfile` is dev-only in core: fine for the moved tests; `fake_app_server` under `test-support` needs no tempfile.

## D. Agent-update findings

15. **Claim:** `start_run`/`pane_shell_family` depend on nothing beyond `PtyBackend`/`SessionKey`.
    **Verdict:** correct.
    **Evidence:** `src-tauri/src/agent_updates/mod.rs:41-116` uses `AgentUpdates::{run_serial, begin_run,
    is_current, abandon}` (all `pub`, core `mod.rs:489, 360, 394, 503`), `ShellFamily`, `render_run_line`, `log`, and
    `SessionKey` (already core, `keitora-core/src/session.rs:7`). Private fields of `RunTicket` are reachable from a
    child module `agent_updates::pane`. Four backend calls: `kill_live`, `spawn`, `pane_shell`, `run_line` (plus
    `kill`, `read_history` in the watcher).

16. **Claim:** "error strings copied exactly".
    **Verdict:** correct but a trap. The unknown-shell message in source is
    `"...can't run the update in;" + 21 spaces + "run the suggested command in your own terminal"`
    (`mod.rs:106`, a collapsed line continuation, verified with `cat -A`). A tidy re-typing changes the
    string. Copy it byte-for-byte, and consider fixing it in a separate commit with a test that pins it
    (no test pins it today; `an_unknown_shell_is_refused_and_its_pane_closed` only asserts a fragment).

17. **Claim:** ten pane tests; nine move; one keeps `ListSessions, Spawn, PaneShell, RunLine`.
    **Verdict:** correct (10 `#[test]` in `agent_updates/mod.rs`; call order at `:217-251`).
    Note the kept test also pins the PowerShell line text; keep it in Tauri.

18. **Claim:** `RunPlan`, `RunEvent`, `SessionsEvent`, `UpdateSession` round-trip into `RunPlan`, `AgentRunEvent`,
    `AgentSessionsEvent`, `UpdateSession`.
    **Verdict:** correct. Core derives only `Serialize` (`mod.rs:164-200`): fine for `to_value` -> `from_value`.
    Field names match (`command`,`cwd`; `cli`,`outcome`; `cli`,`keys[{project,worktree}]`), and `RunOutcome` is
    `tag="type", snake_case` on both sides (`model.rs:52-70` vs `gpui/model/src/agent_updates.rs:119-125`).
    The existing sink already maps four of them (`settings.rs:384-389`).

19. **Claim:** `SettingsSink` "decodes the event too" for `agent-updates://prompt`.
    **Verdict:** partly: `Event::AgentUpdatePrompt` is a struct variant (`backend.rs:130`), and the
    sink's `decode(..).map(Event::X)` pattern (`settings.rs:384-389`) only works for tuple variants.
    **Correction:** add a small `PromptPayload {project, worktree, cli}` deserialize type, or build the event by hand.
    Payload from Tauri is `{project, worktree, cli}` with `cli` as the herdr kind (`"codex"`), which equals
    `CliKind`'s snake_case (`keitora-tasks/src/config.rs:96`).

20. **Claim:** move `is_codex_update_screen` and the `agent-updates://prompt` name into core.
    **Verdict:** correct. Neither is in core yet: `is_codex_update_screen` is `pub` at
    `src-tauri/src/backend/herdr/agent.rs:141` (test at `:578`), and the const is private at
    `backend/herdr/mod.rs:120`. Core `agent_updates` has STATUS/RUN/STOP/RESTART_EVENT only (`mod.rs:30-33`).
    The test at `herdr/mod.rs:8626` references the const and needs the re-export.

21. **Claim:** `live_sessions` = #103's map filtered by CLI via `sessions_of`.
    **Verdict:** correct for the helper (`model.rs:624` exists, takes a `cli_of` closure). Today it is
    `not_yet`, not empty (`real.rs:955`); `restart` already passes `&[]` (`settings.rs:692-695`) and the proposal's
    "live list filled in" is a real change to `Settings::agent_update_restart`.

22. **Claim:** mock behaviour for agent updates (`Invalid` refusal, no run event on `run`).
    **Verdict:** correct (`mock.rs:2333-2351, 3231-3236`), but the proposal's mock-fix list covers drive only.
    **Gap:** `finish_agent_run` neither clears `running` nor emits a status (core `finish_run`
    does), and the mock refuses with `Invalid` where the real `Settings` would map core's `String` to `Failed`.
    The "a run needs a command" and "a run reports running then its outcome" contract cases will fail on
    one side until both are aligned. Add both to the Mock section.

23. **Claim:** `SettingsParts.pane: Option<Arc<dyn UpdatePane>>`; `production()` gives one from `PaneIo`.
    **Verdict:** partly. `SettingsParts` (`settings.rs:401-411`) is constructed as a literal in `production()`
    (`:416`) and `real_tests.rs:750`; others use `..production()`. `Settings` is built in `real.rs:450-457`
    before any sandbox server exists, so "production gets one from `PaneIo`" needs a late-bound handle
    (e.g. `Arc<OnceLock<..>>` set when #103's host starts), not a constructor field.

## E. Guard, clippy, LiveHomes

24. **Claim:** `LiveHomes` gains `~/.claude` and `~/.codex`; each flow path must be inside the sandbox
    and outside every `LiveHomes` folder, checked at the moment of use.
    **Verdict:** partly.
    **Evidence:** `LiveHomes::from_env` (`sandbox.rs:59-82`) holds Keitora homes, `~/.herdr`, the GPUI data
    folder and env homes; not `~/.claude`/`~/.codex`: correct. But (a) `Home`/`State` never keep a `LiveHomes`
    (`real.rs:68-79`: only `sandbox: Option<PathBuf>`), it is used at sandbox create/open only; (b) its only
    public check is `check(root)` (`sandbox.rs:93`), `overlapping` is private; (c) `inside` is `pub(crate)`
    (`sandbox.rs:551`), fine. Because any path that is `inside(root, p)` (canonical) is already outside the
    live homes once `root` passed `check`, the LiveHomes test adds only defence for junctions.
    **Correction:** either plumb `LiveHomes` into `Home` and add `pub(crate) fn overlaps(&self, &Path)`, or drop
    the LiveHomes clause and rely on `inside` + the root check. Also consider env-overridden homes
    (`CLAUDE_CONFIG_DIR`, `CODEX_HOME`) which are live homes too.

25. **Claim:** "Every child gets `HOME`, `USERPROFILE`, `CODEX_HOME` and `CLAUDE_CONFIG_DIR` forced to the
    sandbox user home."
    **Verdict:** partly: `CODEX_HOME` must be `<user>/.codex` and `CLAUDE_CONFIG_DIR` `<user>/.claude`, not
    the user home itself (`Tools::codex_home`, `settings.rs:72-79`; the import reads `$HOME/.claude/projects`,
    `transfer.rs:1827-1829`). Whether a real Codex on Windows honours `USERPROFILE` (Known Folder APIs ignore
    env) is unverified; only the exe-under-`<sandbox>/bin` rule really prevents a live read.

26. **Claim:** the `clippy.toml` bans (`dirs::home_dir`, `UserConfig::load`, `user_config_path`) cover the new
    flow code.
    **Verdict:** partly. They exist (`gpui/backend-real/clippy.toml`) but only catch direct calls from
    backend-real; moved core functions that resolve internally (`persist_worktree_cli`, `claude_projects_dir`,
    `TransferRegistry::global()`, free `trail`/`trail_warn`, `codex_version`) are invisible to it.
    **Correction:** keep only path-taking `_at` APIs in core's public surface, and add
    `keitora_core::transfer::registry::TransferRegistry::global` and `...::trail` to `disallowed-methods`
    (clippy ignores unknown paths until the module exists, so check for "does not refer to" output).
    `LocalStore::open` is already banned (see 12).

27. `live-path-guard`: core's dev-dependency enables it (`keitora-core/Cargo.toml`), so any moved test that
    reaches `user_config_path()`/`keitora_home()` aborts the test process (`live_guard.rs:1-12`). Moved tests
    already use temp registries; the new core `flow` tests must too. Relevant given the clobber incident in memory.

## F. #103 and Backend facts

28. **Claim:** #103 adds `sessions/{host,mod,map,flags,fake}.rs`, `sandbox_server.rs`, `focus/sandbox.rs`.
    **Verdict:** correct, plus extras: `sessions/overlay.rs`, `sessions/tests.rs`, `focus/session_source.rs`.
    `SandboxHost` is at `gpui/app/src/focus/sandbox.rs:104`. `daemon_shutdown` is added to `Backend` by #103
    (`backend.rs` +4 lines); it is not at HEAD, so the "rebase over `daemon_shutdown`" note is right.
    Sandbox server is Windows-only by construction (`\bin`, drive paths, cmd metacharacters, Job, named
    pipes): say so; no unix path exists for any sandbox flow.

29. **Claim:** #103 launch "runs one sandbox agent"; this task makes it pick `<sandbox>/bin/<cli>`.
    **Verdict:** correct, and bigger than "a small change": `SessionPaths.agent` is one path
    (`sessions/mod.rs:60, 357, 388`), `SandboxHome.agent_bin` is the folder, and `check_agent_path` accepts any
    file under it. The pick is CLI-aware work in `launch_steps` plus a rule for an absent `<cli>`.

30. **Claim:** the Backend trait has the five transfer methods, four agent-update pane methods, three drive
    actions and `drives_list`, and `Event::TransferProgress`, `WorktreesChanged`, `AgentUpdate*`,
    `DrivesChanged`.
    **Verdict:** correct (`backend.rs:105-130, 223, 289-295, 392-418, 437-459`). `session_restart` exists
    (`:291`) and is `not_yet` (`real.rs:785`) at HEAD. No `preview_claude_transfer`/`transfer_diagnostics`
    (Out of scope: consistent).

31. **Claim:** transfer events are mapped by serde round trip (`TransferProgress`, `TransferOutcome`).
    **Verdict:** correct. `TransferProgress`: camelCase on both sides, phase snake_case
    (`transfer.rs:225-249` vs `gpui/model/src/transfer.rs:19-42`; core derives only `Serialize`, fine).
    `TransferOutcome` `tag="kind"`, `rename_all_fields="camelCase"` on both; core's extra `reason` on `Fresh`
    is ignored (no `deny_unknown_fields` anywhere in `gpui/model/src`); `Switched{from,to}` use `CliKind`.
    Naming trap: core `TransferPhase` (`transfer.rs:261`: initialize/import/completion) is the failure phase;
    the progress phase is core `ProgressPhase` (`:365`), which equals the model's `TransferPhase`.

32. **Claim:** the app fix ("wait 800 ms, poll until idle, 15 s cap") and `App.tsx:562-584`.
    **Verdict:** correct (`App.tsx:562-584`; deadline is set before the 800 ms delay; it also abandons if the
    active project changed; 400 ms tick). `pane_overlay_store.rs:313-316` injects at once: correct.
    **Gap:** the state read must reach `idle`. On #103 the session state comes from hook rows
    (`real.rs` sessions are hook rows). A bare fake codex run with no args writes none, so the wait will
    always time out. Either the fake codex writes an idle hook row on start, or the test seeds one with
    `Sandbox::write_hook` (`sandbox.rs:302`).

## G. Counts and line refs (spot-checked, all within tolerance)

- Test counts: `transfer.rs` 128, `transfer_registry.rs` 32, `agent_switch.rs` 10, `codex_env.rs` 11 = 181: correct.
  Harness tests: 35 (`thin_harness_*` 7, `closed_stdout_*` 1, `import_over_*` 27): correct. "165 of 181 move,
  ~16 stay": the stays I can name are 12 (`:3401, :3468`, the 4 `release_codex_session_*` at `:6231-6309`, 4 in
  `agent_switch`, 2 `persist_under_gate_*`), so "about 168 move" is closer.
- `transfer.rs` symbol lines in `research/transfer.md`: all spot-checked ones match except
  `resolve_project` (567, not 568), `changes_worktrees` (577), `is_active_writer_error` (1081, not 682);
  cosmetic. `transfer_claude_to_codex` is 769-907 and `transfer_codex_to_claude` 919-987 (proposal says 909/989).
- `transfer_code_never_resolves_the_active_project` (`:6362`) does `include_str!("transfer.rs")` and splits at
  `#[cfg(test)]\nmod tests`: it must be rewritten to walk every file under core's `transfer/` and the GPUI flow
  module, not only moved.
- `real.rs` stub lines: transfer 1002-1023, agent update 947-959, drive 789-797, `not_yet` helper 364: correct.
- `poll.rs` has exactly two revisions (sessions, tasks) and a 2500 ms period: correct.
- Mock transfer facts (`TransferScript` 438, `step_transfers` ~2493, trait impls ~4083): not re-read line by
  line; the headline behaviour in `research/transfer.md` section 5 matches what `mock_overlay_tests.rs` asserts.
  I did not verify the 16 mock overlay test count.
- Not verified: macOS/unix compilation of anything moved (no build allowed); that `Codex` itself honours
  `USERPROFILE` on Windows.
