# 02 Sandbox, sign-off and coexistence removal (W2) and guard shrink, #234, #235 (W5)

## Goal

Remove the app-level sandbox, the live/sandbox capability matrix, the sign-offs and the "preview beside the user's own Keitora" coexistence rules from production, keeping the real hazard rules as plain rules (W2). Then shrink the guard and server code to the rules every run uses and fix #234 and #235 (W5). This absorbs #234 (live gate vs a stock herdr in another home) and #235 (deps and settings writes only work on a sandbox).

## Context

| # | Question | Decision |
|---|---|---|
| D2 | Sign-offs | Delete them all: live permissions, `KEITORA_GPUI_LIVE_*`, and the Settings → Preview switches. The app works fully on its home. |
| D5 | Agents under test | Use the real launch path: Fake agents sit on the configured CLI path or PATH. Hash vetting, the sandbox grammar and the sandbox pane profile leave production. |
| D6 | Home-overlap rails | Test-support only; the app trusts its settings. The `cfg(test)` live-path guard in `keitora-tasks` stays. |

Each call was checked against the source cited. These are the refine-pass calls (made by the planner, listed for review at the gate).

| # | Call | Why / source |
|---|---|---|
| R3 | **The on-disk layout stays unchanged.** Data folder, `live-herdr\` (resume.db, session flags), `drive-claims.txt`, the state files, and the first-run import targets keep their paths. Only the constants move and get neutral names (out of `signoff.rs::LiveShellLayout`). | The session `server_id()` is the herdr home path (`sessions/mod.rs`, `Sessions::server_id`). It is stamped into drive baselines, and the turn engine ignores other servers' deliveries (`keitora-tasks/src/drive.rs`, the `server` field of the baseline). Moving the paths would orphan resume records and in-flight drives for the user's own dogfood install. Keeping them costs nothing. Inert, smoke-only pieces (`shell_env`, `inert_db`) are deleted. |
| R13 | **Keitora is the only app.** The rules that exist only because "the user's own Keitora owns it" go. The real hazard rules stay as plain rules (see W2's table). | Adversarial review B1 and I3. Sources: `writable_registry` (`real.rs`, `State::writable_registry`), `setup.rs` module docs, `tasks.rs` module docs, `health.rs` (`decide`, `NOT_REPAIRED_*`), `gpui/backend/clippy.toml`. |
| R15 | **status.db: recreate the file when no live writer holds it** (as the Tauri app did). Keep the lease. Drop the "never delete, shared with every Keitora build" mode. Fix the stale "never reports session rows" header (`status.rs` module docs). `publish_views` does report them. | `status.rs` (`StatusLink::start`), `keitora-core/src/status/publisher.rs` (`OpenMode`). A leftover Tauri-era status.db with an older schema would otherwise keep drive and dispatch serving closed forever (`keitora-tasks/src/status_store.rs`, `no_live_writer`). |
| R17 | **CI baseline first.** Before W2, add one CI configuration that builds and tests the main identity. Delete only tests that assert sandbox, sign-off, Shared-gate or preview behaviour (`off_*_still_refuses`, signoff_sites). Re-point real-path suites to Test homes. | CI runs only the preview identity today (`ci.yml`, the `cargo test --workspace` step). The shipped Main path (`AfterCutover`, `LiveOptIns::all`) has almost no CI coverage. |

Related decisions: D2 (delete sign-offs), D5 (real launch path; hash vetting, the sandbox grammar and the sandbox pane profile leave production), D6 (home-overlap rails are test-support only; the `cfg(test)` live-path guard in `keitora-tasks` stays). R17 (CI baseline first, delete only tests that assert sandbox, sign-off, Shared-gate or preview behaviour) is quoted because it governs which tests go. About 61 of the 129 GPUI tasks were spent porting sandbox-only behaviour to real projects, or patching leaks between the two worlds.

## Rules for the whole workstream

These remove the judgement calls. Every W2 and W5 commit follows them.

1. **Test rule.** A test that asserts sandbox, sign-off, Shared-gate, Strict-gate, live-smoke or preview behaviour is deleted. Every other test keeps its assertions and only swaps its fixture to a Test home (doc 03). A test is never deleted because it is hard to move.
2. **Dead-code rule.** Clippy runs with `-D warnings`, so a commit that removes the last caller of a private or `pub(crate)` item deletes that item in the same commit. Public items of the library crates (`keitora-terminal`, `keitora-ui-model`, `keitora-core`) do not warn when unused; those are deleted in the family commit that names them below, or in W5 for the terminal crate's server.
3. **Enabling rule.** A commit that turns an operation on (it was refused on the user's home before) adds a test for it in the same commit, through the Backend call on a Test home. [10-parity-and-cleanup.md](10-parity-and-cleanup.md) keeps the checklist; the tests themselves land here.
4. **Names rule.** No task numbers or "Stage N" in code, test names, comments or commit messages (AGENTS.md). Tests are named for behaviour.
5. **Wording rule.** A user-facing string describes what the app does or cannot do. It never names a mode, "the preview", "sandbox", "sign-off", "permission" or a Settings switch.

## Prerequisites (other docs; W2 does not start before they land)

| Needs | From | Why |
|---|---|---|
| A main-identity CI configuration, green | CI baseline (R17) | W2 deletes tests; CI must prove the shipped path first. |
| `RunSettings` threaded from `main` | [01-run-settings.md](01-run-settings.md) | `Home::new(&RunSettings)` and the helpers that take settings. Fields W2 relies on beyond doc 01's list: `ubt_log: Option<PathBuf>` and `scan_processes: bool` (a Test home turns the process scan off), `claude_projects`, `agy_state_dir`, `codex_home`, `user_home` (R7), the herdr binary, and the app data folder. |
| `keitora-test-home` with `TestHome::state()`-style fixtures, the rails, and the fake agents | [03-test-home.md](03-test-home.md) | Every re-pointed test. |
| `keitora-fake-agents` hooks use their own containment check instead of `ResolvePolicy::sandbox` (`crates/keitora-sandbox-fake/src/hooks.rs`, the `ResolvePolicy::sandbox(root)` call) | [03-test-home.md](03-test-home.md) | W2-9 deletes `ResolvePolicy` from `keitora-tasks`; the fake would not compile otherwise. |

## Design

### No sandbox, no sign-offs, no coexistence (W2)

**Delete from production** (verified against the tree; by symbol, because line numbers drift):

- `gpui/backend/src/sandbox.rs`: the seeders and rails move to W3, the layout constants to R3 (`DataLayout`, below), and `filter_registry`, `problems`, `Sandbox`, `inside`/`require_inside` (sandbox uses only; `same`/`plain` helpers move with W3 if tests need them) are deleted. `LiveHomes` (the overlap rail) moves to W3.
- the `Sandbox` variants of `SessionMode`, `Tools`, `ViewScope`, `HookPolicy`, `Setup`, `RepairHome`, `WriteDb`, `FlowHome`, `FlowEnv`, `StatusTarget`, `SessionPlace`, `AgentGrammar`, `HomeScope`, then each enum's surviving variant collapses (see the table below)
- `launch.rs`: `SANDBOX_ENV`, `sandbox_dir`, `choose`, `choose_live_smoke`, `live_smoke_launch`, `choose_live_projects`, `SIGNOFF_REFUSED`, `NO_DATA_DIR`, `LiveShellLaunch.signoff`; the whole `Launch`/`SessionPlace` pair goes in the last W2 commit and `main` calls `Home::new(&RunSettings)` plus the live server build instead
- `confine_to_sandbox` (`gpui/backend/src/lib.rs`)
- `keitora-tasks`: the global `RESOLVE_POLICY` with `set_resolve_policy`/`resolve_policy`, `ResolvePolicy`, `effective_config_with` (its body becomes `effective_config`), `check_inside_sandbox`, `check_resolved_inside_sandbox`, and the two error variants only the sandbox policy returns: `ResolveError::OutsideSandbox` and `ResolveError::Unconfigured` (`config.rs`). Their other matches go with them: `keitora-cli/src/main.rs` (the `e @ (Unconfigured | OutsideSandbox)` arm) and `gpui/backend/src/sessions/mod.rs` (the `Unconfigured` arm in worktree resolution). The 4 tests at the end of `config.rs` that assert `OutsideSandbox` are deleted. `src-tauri` uses none of these.
- `keitora-core`: `OpenMode` (both variants) and `StatusWriter::open_or_standby` in `status/publisher.rs`, and the `NeverDelete` test there. `StatusPublisher::start`/`open` keep one behaviour, recreate when no live writer holds the file (R15).
- `flows/guard.rs`: `require_sandbox`, `is_sandbox`, `vet_exe` and the file-hash helpers it alone uses (`sha256`, `vet_file`, `final_path`, `FAKE_NOT_BUILT`), `SANDBOX_DIRS`, `WINDOWS_ONLY` (the flows keep their own `cfg(windows)` check), `FlowGuard::inside`, `spawned_env`, `cli_command`, `transfer_home`
- `flows/drive.rs`: `open_sandbox_store`
- the sign-offs:
  - `gpui/model/src/signoff.rs` (`LiveSignoff`, `RegistryWriteSignoff`, `LiveTasksSignoff`, `LiveAgentsSignoff`, `LiveDriveSignoff` and every `LIVE_*_ENV`), `LivePermissions` (`real.rs`) and `LiveOptIns` with `from_env`, `mint`, `permissions` (`launch.rs`)
  - the `_signoff: LiveAgentsSignoff` token inside the terminal crate's `LiveAgents` (`sandbox_server.rs`)
  - the sandbox-versus-live split of the dispatch gate: `live_dispatch_gate` folds into one `dispatch_gate` (see "Surviving rules", row "dispatch")
  - `recovery.rs` (`gpui/backend/src/sessions/recovery.rs`) and `gpui/model/src/recovery.rs`: `LIVE_LANES_NEED_RELAUNCH` and `LIVE_LANES_NEED_RELAUNCH_REASON`, with the banner test in `gpui/app/src/banners_tests.rs`
  - `launch.rs` `choose_live_projects` / `SIGNOFF_REFUSED` (the doc's earlier text put these in `real_projects.rs`; app-side `real_projects.rs` holds `opt_ins`, `Build::gate_policy`, `applies`, `start` and the `preview.json` store, and is deleted too, with `state_file.rs` `load_real_projects`/`save_real_projects`)
  - every "needs a sandbox until sign-off" refusal (the `LIVE_*` and `*_SANDBOX_ONLY` constants)
  - Settings → Preview (`gpui/app/src/settings/preview.rs`, the `preview` field and `PreviewSection` in `settings/mod.rs`, `preview.json`)
  - `gpui/backend/tests/signoff_sites.rs`
- the app CLI's mode surface (`gpui/app/src/cli.rs`): the `sandbox` subcommand and `SandboxArgs`, `screenshot --sandbox`, `session-smoke --sandbox` and `--live-home --lane`, `--real-account` (`sandbox_real_account`), `SandboxTerminals`, `BackendChoice`/`TerminalsChoice`, and the `live` subcommand with `--read-only`/`--live` (`live_home`, `real_projects`, `smoke_lane`). Not named in the earlier text, but they are the same modes. `session-smoke` and `screenshot` stay in the CLI until W9 moves them, with `--sandbox DIR` replaced by the Run-settings home flag from doc 01 (`--home DIR`), so no tool is orphaned between W2 and W9.
- `focus/sandbox.rs` `Plan`/`plan`/`uses_preview_server`/`home_for`, and `shell/identity.rs` `DataDir::Sandbox`. `SandboxHost` and the live host builder stay until W4 renames and moves them.
- the `gpui-sandbox` bin (`gpui/backend/src/bin/gpui-sandbox.rs`, with its `[[bin]]` entry)

**Rename instead of delete.** These carry sandbox names but serve real homes:

| Today | New name |
|---|---|
| `SandboxUpdatePane` (`flows/agent_update.rs`) | `AgentUpdatePane` |
| `keitora_core::agent_updates::SANDBOX_SHELLS` (`agent_updates/pane.rs`, used by `agent_update.rs` and 4 core tests) | `UPDATE_PANE_SHELLS`. `HOST_SHELLS` stays; it goes with src-tauri in W10. |
| `keitora_terminal::sandbox_server::SANDBOX_SYSTEM_VARS` (re-exported as `SYSTEM_VARS` in `guard.rs`) | `SYSTEM_VARS`, defined in the terminal crate (W5-1) |
| `LiveShellLayout`, `LIVE_SHELL_DIR` (`gpui/model/src/signoff.rs`) | `keitora_core::run::DataLayout` in `crates/keitora-core/src/run/layout.rs` (W2-0). Fields: `root` (`<data>\live-herdr`, constant `SERVER_DIR = "live-herdr"`), `herdr_home` (`<root>\herdr`), `resume_db` (`<herdr_home>\resume.db`), `drive_claims` (`<root>\drive-claims.txt`), `transfer` (`<data>\transfer`). `bin`, `inert`, `shell_env` and `inert_db` are deleted. A test pins the five paths (R3). |

**Which rule survives, per enum and coexistence rule (R13):**

| Today | After |
|---|---|
| `Home` (six constructors: `sandbox`, `live_smoke`, `live_projects`, `live`, and the test-only `unsandboxed`, `live_at`; about 20 mode predicates) | One `Home::new(&RunSettings)`. The predicates disappear: `real_projects`, `real_lanes`, `has_lane`, `lanes_pending`, `runs_live_shells`, `lane_scope`, `sandbox_root`, `live_tasks`, `live_drive`, `types_into_live_shells`, `agents_on_live_lanes`, `live_update_refusal`, `permissions`, `status_target_as`. The helpers (`codex_home_in`, `transcript_dirs`, `live_flows`) take settings. `live_drive_open`/`live_dispatch_open` keep only their `no_app_running` check, renamed `status_db_is_free_or_ours` (below). |
| `writable_registry` refuses real data. `set_active_project` writes the app's private `pick` (`real.rs` `State::writable_registry`, `set_active_project`, `remove_project`, `reorder_projects`; `drive_serve.rs` request-resolution call) | One `State::registry_for_write() -> Result<&Path, BackendError>` replaces `writable_registry` and `setup_registry`. It runs `keitora_tasks::registry_round_trips_at` before every write and returns the registry path. It is the only way to the write bans in `clippy.toml` (the CLI writes the registry too). Set-active writes the registry's `active` (`registry::set_active_at`), and the private `LiveActive` pick, `ViewScope::Live.pick`, `take_pick_forgotten`, `put_back_pick_forgotten`, the "forgot_pick" field of `Loaded`, and `preview.json` go. Health's shown project (`health.rs`, `shown`) then matches. |
| `Setup` never writes `active` and refuses legacy import or worktree removal (`setup.rs` module docs) | One `Setup` struct (`registry: &Path`). `onboard` calls `registry::onboard_at` (activates, as the Tauri app did), the sandbox-only `check_sandbox_project` and `confine` are deleted. `detect_legacy` scans every registered project's root with `registry::find_in_tree_legacy` (it scanned `<sandbox>\repos`). `migrate_legacy` and `set_worktrees` with removals are allowed; removal closes the removed worktrees' sessions only after the registry write succeeded (existing order). Legacy import and worktree removal keep a confirm in the UI (doc 10). |
| `WriteDb` opens existing task DBs only (`tasks.rs` module docs) | `WriteDb` and `write_db` collapse into `State::task_store_for_write(db)`. Missing DB: create it (`SqliteBackend::open`, `LocalStore::open`). Existing DB on this build's schema: open it. Existing DB on another schema: open it (migrating in place) only when this build owns the managed `keitora` CLI (`owns_cli`, the same flag `RefreshCli` uses, so the CLI on PATH is this build's and cannot be locked out); otherwise refuse with `ExistingDbError::Schema`. The error text in `keitora-tasks/src/existing.rs` becomes "the task DB at {path} has schema {found}, and this build expects {expected}: task changes stay off until the keitora CLI and Keitora run the same version". |
| `RepairHome` (health): `RequestPass` refused, `RefreshCli` gated (`health.rs` `decide`) | `RepairHome` is deleted; `decide(remedy, shown, owns_cli)`. `RequestPass` is allowed. `RefreshCli` keeps `owns_cli`, so a dev build never overwrites the `keitora` on PATH. `ReinstallHooks`/`SyncAgyHooks` keep the shown-project rule (a real hazard: hook files live in the user's repositories), text `FILL_NOT_SHOWN`. |
| `StatusTarget` (sandbox file vs the user's own, never-delete) | One target, recreated when no live writer holds it (R15). The snapshot TTL (`set_snapshot_ttl(STALE_READ_MS)`) applies always (it was set for the shared file only). `writer_version` is left to doc 09 (brand). |
| Lanes fixed at start (`LANES_PENDING`) | Lanes refresh on registry change (R14, doc 10). W2 keeps today's empty-lane behaviour (`LANES_PENDING`, `Home::lanes_pending`, `real_projects::NO_LANES` moves out of the deleted `real_projects.rs` into the shell code that shows it); doc 10 deletes all of it when the refresh lands. The refresh is not a W2 prerequisite. |
| `gpui/backend/clippy.toml` (90 write and resolution bans, reason "the user's own Keitora owns it") | Re-examined ban by ban: see "clippy.toml verdicts". 87 stay with new reasons, 3 inert ones go. |
| Deps install/upgrade sandbox-only (#235) | Allowed on the home. `Tools` becomes one struct and `DepsService` is built from it for the home (W2-9). The upgrade confirm stays (`dialog/deps_upgrade.rs`, `LIVE_NOTE`), because it restarts herdr under running sessions. |
| `brand::pick` (20 text sites) | One string each, or deleted: see "brand::pick sites". |
| `SessionMode::{Sandbox, LiveShell}` | One path, the live-shell path. Relaunch order: create the new shell pane first (so a refused live gate leaves the lane as it was), then close the old pane and reset the lane's hook row, then run the agent in the new pane. `revet` (sandbox hash re-vet) is deleted; the launcher's executable is used as given. `takes_lines` and `paste_line` use the live rule: a pane takes lines only when it runs the worktree's agent (`runs_users_agent`, renamed `runs_agent`). |
| Dispatch gate pair `dispatch_gate` / `live_dispatch_gate` (`tasks.rs`) | One `dispatch_gate(row, live, agent, settling)`: today's `live_dispatch_gate` (stale rows are no answer; the pane must run the worktree's agent, else `Gate::NoAgent`). Typing into a bare shell would execute the text, which is a hazard rule and not a mode. A Test home's fake agent satisfies `agent` because the pane's foreground image is the registry's CLI path (D5). |
| Dispatch request serving: sandbox takes all, real projects take only fresh requests for a lane whose pane runs an agent (`takes_live_request`) | The real-projects rule for everyone, minus "left for the user's Keitora": a request is taken only when its lane's pane runs an agent and it is younger than `REQUEST_MAX_AGE_SECS`; an older request is refused as expired (the sandbox's rule, which the user's Keitora did on live data). A request for a bare-shell lane is left as filed. |
| `Home::no_app_running` (no Keitora app holds `status.db`) gating drive and dispatch serving | Renamed `status_db_is_free_or_ours`. It still calls `keitora_tasks::no_live_writer`; the single-instance lock and the writer lease are the kept rules. The permission checks around it go. |

Non-Windows platforms run the same path. macOS releases are paused (D4). The macOS build must compile, and its unit tests must pass in CI. The live flows (`LiveFlows`, transfer, switch, update line, vet) stay Windows-only exactly as today (`cfg(windows)` in `guard.rs`); off Windows the one `flows` fact is false and the refusals say "Keitora can't ... on this platform" (see the `NO_SWAP` and `NO_AGENT_LAUNCH` rows below).

**Kept as behaviour, because these are correctness rules and not modes:**
- `vet_live_agent`, including its forbidden folders
- the AfterCutover live gate (#234 refines it, W5-3)
- the status.db writer lease
- the single-instance lock
- the server env scrub
- the registry round-trip check
- the pane-runs-the-agent typing guard
- the shown-project hook-fill rule
- the `owns_cli` rule for `RefreshCli`

### W2 families, in commit order

Order is leaf first: the sign-offs go before the sandbox branches, so a sandbox-only test is touched exactly once (when its mode dies) and a live-path test is touched exactly once (when its token dies). Each row is one commit, builds, runs the touched crates' tests, and follows the rules above.

| # | Commit message | Production sites | Surviving rule | Tests |
|---|---|---|---|---|
| W2-0 | `refactor(backend): build a home from run settings` | Add `Home::new(&RunSettings)`, `RegistryView::at(path)`, `keitora_core::run::DataLayout`, and a `test_state()` fixture in `real_tests.rs` over `keitora-test-home`. Additive only: the old constructors still exist. | Layout paths frozen (R3). | New: `a_home_from_settings_reads_the_registry_the_settings_name`, `the_data_layout_keeps_the_frozen_paths`. |
| W2-1 | `refactor: drop the live smoke and the read-only live home` | `Home::live_smoke`, `Home::live`, `launch::choose_live_smoke`/`live_smoke_launch`, `LaneScope`/`lane_scope`, `SessionMode::LiveShell.scope`, `LivePanes::Inert` consumers, `GatePolicy::Strict` use, CLI `live --read-only`, `session-smoke --live-home --lane`, `DataLayout.bin/inert`. | None; the smoke runs on a Test home through the one path (harness, doc 08). | Delete: `the_live_smoke_resolves_its_lane_read_only_up_front`, `the_live_smoke_refuses_what_it_cant_resolve_or_would_overlap`, `live_world`/`smoke` helpers (`launch.rs`), the live-home cases in `cli.rs` and `focus/session_smoke.rs`, the inert-db case in `sessions/tests.rs`. |
| W2-2 | `refactor(terminal): keep one live gate policy` | `GatePolicy` (Strict, Shared) and `LiveGate::shared`/`with_policy`, `live_gate::exclusive`, `live_gate::clear_of_live_panes` (the `empty_ok` parameter of `lane_clear` is always true), `LivePermissions.gate`, app `Build::gate_policy`, `live_update_refusal`'s Shared case. `LiveGate::new(reads)` means the after-cutover gate; `clear_after_cutover` is renamed `lane_gate`. | The AfterCutover gate (#234 refines it in W5-3). | Delete: the `shared_*` and `exclusive` cases in `live_gate_tests.rs`, `GatePolicy` cases in `sandbox_server/tests.rs`, `real_projects.rs` `gate_policy` test, `live_flow_tests.rs` shared-gate cases. Keep and rename the after-cutover tests (W5-3 sets final names). |
| W2-3 | `refactor(backend): allow registry edits on the home` | `RegistryWriteSignoff`; `State::registry_for_write` replaces `writable_registry` and `setup_registry`; `Setup` collapse; set-active writes the registry; remove `LiveActive` and `preview.json`'s pick; `LIVE_REGISTRY_READ_ONLY`, `LIVE_SETUP_NEEDS_SIGNOFF`, `LIVE_REMOVAL`, `LIVE_IMPORT`; settings and drawer writes (`Settings::writable`, `drawer.rs` `keep_inside` for the live arm). | Round-trip check on every write; shown project is the registry's `active`. | Delete: sign-off refusals in `drawer_tests.rs`, `setup_tests.rs`. New (each through `RealBackend` on a Test home): `set_active_writes_the_registrys_active_project`, `reorder_projects_writes_the_registry_order`, `remove_project_writes_the_registry_and_closes_its_sessions`, `onboarding_a_project_makes_it_active`, `a_legacy_config_in_a_registered_repo_is_found_and_imported`, `removing_a_worktree_closes_its_session_after_the_registry_write`, `a_registry_write_is_refused_when_the_file_does_not_round_trip`, `a_settings_save_writes_the_registry`. |
| W2-4 | `refactor(backend): allow task changes on the home` | `LiveTasksSignoff`; `WriteDb`/`write_db`/`LIVE_TASKS_REFUSAL`/`LIVE_HOME_REFUSAL`; `tasks_writable` (backend, `Backend` trait method, mock, `board/mod.rs` read-only branch, `inspector.rs` `READ_ONLY_NOTE`); `live_dispatch_gate` folded into `dispatch_gate`; `takes_live_request` rule above; `existing.rs` message. | Task DB create allowed; schema rule above; pane-runs-agent guard. | Delete: `tasks_tests.rs` sign-off refusals, `inspector_tests.rs` read-only note test, `tasks_writable` cases. New: `a_task_db_is_created_when_a_write_finds_none`, `an_older_task_schema_is_migrated_when_this_build_owns_the_cli`, `an_older_task_schema_is_refused_when_another_cli_may_read_it`, `a_dispatch_types_only_into_a_pane_that_runs_the_agent`, `a_dispatch_request_for_a_bare_shell_lane_is_left_as_filed`, `an_expired_dispatch_request_is_refused_unprocessed`. Move: `live_dispatch_gated.rs` (the real-server dispatch test, already the real path) to a Test home; `tests/sandbox_dispatch.rs` re-pointed in W2-11. |
| W2-5 | `refactor(backend): launch agents on the home without a switch` | `LiveAgentsSignoff` (backend, model and the terminal crate's `LiveAgents._signoff`), `agents_on_live_lanes`, `SessionPaths.live_agents`, `LIVE_NOT_RESTARTED`, `LIVE_LANES_NEED_RELAUNCH*`, `Home::live_flows` unconditional, `NO_LIVE_RELAUNCH` renamed `NO_AGENT_LAUNCH` (below). | `vet_live_agent` and its forbidden folders. | Delete: the recovery "needs relaunching" cases (`sessions/recovery.rs`, `model/recovery.rs`, `banners_tests.rs`), `sandbox_server/tests/live_agents.rs` cases that assert the no-agent scope. New: `recovery_queues_every_owed_lane_through_the_launcher`, `a_restart_on_a_lane_launches_the_agent`. |
| W2-6 | `refactor(backend): serve drive requests and health passes on the home` | `LiveDriveSignoff`, `live_drive`, `live_drive_open`, `drive.rs` live/sandbox split (`require_sandbox("driving a worktree")`, `open_sandbox_store`), `drive_serve.rs`/`drive_live.rs` sandbox branches, health `RequestPass`. | `status_db_is_free_or_ours`; the launcher/swap rules. | Delete: `off_*_still_refuses` and drive sign-off cases in `flows/tests.rs`, `health_tests.rs`. New: `a_drive_request_is_served_on_the_home`, `a_wake_on_a_lane_with_no_agent_is_refused`, `a_health_request_pass_runs_on_the_home`. |
| W2-7 | `refactor(app): remove the live sign-off and the Preview settings` | `LiveSignoff`, `LIVE_ENV`/`LIVE_SIGNOFF`, `mint`, `LiveOptIns`, `from_env`, `permissions`, `LivePermissions` (now empty), app `real_projects.rs` and `preview.rs`, `state_file` real-projects keys, `signoff.rs` (the file goes; `DataLayout` already moved), `signoff_sites.rs`. | None. | Delete: `tests/signoff_sites.rs` (3 scans), `launch.rs` permission/opt-in tests, `real_projects.rs` and `preview.rs` tests, `first_run_tests.rs` sign-off cases (re-pointed to `DataLayout`). |
| W2-8 | `refactor(tasks): resolve projects one way` | `ViewScope::Sandbox`, `RegistryView::sandbox`, `filter_registry`, `problems`, `keep_inside`, `confine_to_sandbox`, `keitora-tasks` `ResolvePolicy`/`effective_config_with`/`OutsideSandbox`/`Unconfigured`, `keitora-cli` match, `sessions/mod.rs` arm, fake-agent dependency (prerequisite). `RegistryView` keeps `path`; `resolve` = `effective_config`. | Resolution is the permissive one the Tauri app and CLI always used. | Delete: `tests/sandbox_resolve.rs`, `config.rs` sandbox-policy tests, `registry_view.rs` sandbox tests, `sandbox.rs` filter tests. |
| W2-9 | `refactor(backend): one tools and hooks policy, deps on the home` | `Tools::Sandbox`/`Tools::None` collapse to `struct Tools { user_home, keitora_home, herdr_bin, discover }` built from `RunSettings`; `DepsService` built for it; `SANDBOX_ONLY`, `WRITES_SANDBOX_ONLY`, `sandbox_npm`, `sandbox_version`; `HookPolicy::{Nothing, Sandbox}` and `HookGrant` (hooks always write; `bin_sources` always includes the app CLI and the one on PATH); `RepairHome`; `agy_hooks_file(home, sandboxed)`; `NOT_REPAIRED_READ_ONLY`/`NOT_REPAIRED_NO_SERVE`. #235 is closed here. | Hook writer limited to the shown project (`FILL_NOT_SHOWN`); `RefreshCli` by `owns_cli`. | Delete: sandbox cases in `health_tests.rs`, `hooks.rs` tests that use `HookPolicy::Sandbox`, `settings.rs` sandbox-only cases. New: `deps_install_runs_on_the_home`, `deps_upgrade_runs_on_the_home_after_the_confirm`, `a_pinned_herdr_is_taken_from_any_path`, `a_settings_write_changes_the_registry`, `hooks_are_written_into_every_worktree_of_the_shown_project`. |
| W2-10 | `refactor(backend): flows run on the home only` | `FlowHome::Sandbox`, `FlowEnv::Sandbox`, `FlowGuard` sandbox methods, fake-hash vet helpers, `SANDBOX_DIRS`, `FAKE_NOT_BUILT`, the sandbox arms in `transfer.rs`, `agent_update.rs`, `drive_*.rs`; renames (`AgentUpdatePane`, `UPDATE_PANE_SHELLS`). `FlowGuard` keeps `LiveFlows`, `vet_live_codex`, `live_child_env`, `live_paths`, `update_program`/`update_line`. | Live flow env and vet. | Delete: the sandbox cases of `guard.rs`'s own test module (fixture + 1000 lines shrink), `flows/tests.rs` sandbox cases. Move: the remaining `flows/tests.rs` cases and `live_flow_tests.rs` to the Test home fixture. |
| W2-11 | `refactor(backend): sessions run on the home only` | `SessionMode::Sandbox`, `SessionPlace::Sandbox`, `Home::sandbox`, `SessionPaths.sandbox_root`, `revet`, `reset_hook`'s order (see table), `takes_lines`/`paste_line` sandbox arms, `StatusTarget::Sandbox`, `OpenMode`/`NeverDelete`, `fake_source`/`with_fake_source`. | One session path (table above). | Move: `sessions/tests.rs` (213 sandbox mentions; the largest re-point), `tests/sandbox_drive.rs` and `tests/sandbox_dispatch.rs` (renamed `home_drive.rs`, `home_dispatch.rs`), `status.rs` tests (`Sandbox` target becomes the one target). Delete: tests asserting the sandbox hook-reset order as a mode. |
| W2-12 | `refactor(app): remove the mode surface from the cli` | `cli.rs` items above, `focus/sandbox.rs` `Plan`/`plan`/`uses_preview_server`/`home_for`, `DataDir::Sandbox`, `shell/mod.rs` and `main.rs` branches, `gpui-sandbox` bin, `SandboxTerminals`. `main` builds `Home::new(&RunSettings)` and the live host. | None. | Delete: `cli.rs` tests of the removed flags; `shell/mod.rs`, `identity.rs` `DataDir::Sandbox` cases. Keep: `session_smoke.rs` tests re-pointed to a Test home. |
| W2-13 | `refactor(backend): delete the sandbox module and the old home constructors` | `sandbox.rs` (seeders already in W3), `Launch`/`launch.rs`, the old `Home::{sandbox, live_projects, live_smoke, live, unsandboxed, live_at}`, `Tools::None`, `lib.rs` exports, the 9 deleted `brand::pick` constants and the single strings below, `clippy.toml` rewrite, `wording_tests.rs`, `tests/common/mod.rs` and `tests/live_canary.rs` (canary now asserts "a Test home touches nothing outside its root"). | `Home::new(&RunSettings)` only. | Move: `real_tests.rs` remainder, `health_tests.rs`, `setup_tests.rs`, `drawer_tests.rs`, `tasks_tests.rs`, `managed_cli_tests.rs` remainder to the Test-home fixture. Delete: `wording_tests.rs` cases that assert preview wording; keep the rule "no user-facing text says preview, sandbox or sign-off" as one test over the constants (`user_facing_texts_name_no_mode`). |

If a commit's test move is too large to review, split it into "move" (fixture swap only, no assertion change) and "delete" commits, in that order.

### clippy.toml verdicts (`gpui/backend/clippy.toml`, 90 bans)

The ban list moves with the backend crate into `keitora-live` (W4); the verdicts are applied in W2-13 (and each family commit updates the reasons it touches). Comment headers in the file change from "a sandbox's, or the live one after the user signs off" to "the registry, tools and homes come from RunSettings".

| Group | Count | Members | Verdict | New reason |
|---|---|---|---|---|
| Process resolution | 27 | `UserConfig::load`, `user_config_path`, `resolve_active`, `keitora_home`, `resolve`, `Config::find_active`, `status_db_path`, `hook_log::{hook_log_dir, hook_log_path}`, `ProjectConfig::resolve_sidecar_path`, `managed_keitora_bin_dir`, `dirs::{config_dir, data_dir, data_local_dir, home_dir}`, `keitora_on_path`, `keitora_on_path_fresh`, `bundled_cli`, `Config::resolved_worktrees`, `projects::{list_projects, current_project, projects_overview}`, `worktrees::{worktrees, worktrees_in, set_worktrees}`, `stores::{registry, shared}` | Keep all | "resolves from the process environment or the OS profile folder; take the path from RunSettings". `keitora_on_path*`/`bundled_cli` keep "only the hook writer's `LivePaths::discover` names the host's PATH". `dirs::*` is also how R7 is enforced in this crate. |
| Registry and config writers | 35 | `registry::{set_active_at, reorder_projects_at, remove_project_at, onboard_at, register_at}`, `register_checked`, `tasks::create_worktree`, `create_registered_worktree`, `set_registered_worktrees_at`, `UserConfig::{update_at, modify_at, try_update_at, save_to, set_herdr_bin_at, set_skip_permissions_at}`, 14 `config_edit::*` setters, `discovery::{set_project_worktrees_at, repair_project_worktree_paths}`, `ProjectConfig::{write, write_initial, write_initial_new}`, `tasks::migrate_legacy` | Keep all | "registry and `keitora.toml` writes go through `State::registry_for_write`, which checks the file round-trips first (the `keitora` CLI writes it too); the call site allows the ban with that reason". |
| Task stores and cwd | 7 | `SqliteBackend::open`, `LocalStore::open`, `open_backend`, `current_worktree`, `current_worktree_in`, `git_toplevel`, `config_path` | Keep all | `open` ones: "creates or migrates a DB; use `State::task_store_for_write`". `open_backend`: "picks a store by config (a GitHub one reaches the network)". The rest: "the process's working directory; the app acts as keitora". |
| Inert | 3 | `keitora_lib::backend::herdr::env::{HerdrEnv::resolve, HerdrEnv::with_exe_and_home, HerdrEnvOptions::from_process}` | Drop | `keitora_lib` is `src-tauri`'s library, not a dependency of the backend: clippy ignores them. They go with the Tauri deletion in practice; dropped here so the file lists only live rules. |
| Settings services | 4 | `discover_cli_cached`, `discover_cli`, `deps::tier2::{cleanup_staging, prune}` | Keep all | "tool discovery goes through `Tools::discover` (machine discovery or explicit paths from RunSettings)"; "the deps service owns cleanup under the Keitora home; the backend never calls it". |
| Transfer registry | 3 | `TransferRegistry::global`, `trail`, `trail_warn` | Keep all | Reason unchanged (the backend keeps its own handle). |
| Launch token | 1 | `VettedExe::host_trusted` | Keep | "only `FlowGuard::vet_live_codex` makes a launch token". |
| herdr env | 2 | `keitora_terminal::herdr::{HerdrEnv::from_process, keitora_home}` | Keep both | "the herdr environment and the Keitora home come from RunSettings". |
| Process-registry variants | 8 | `registry::{migrate_legacy, remove_project, reorder_projects, set_active, onboard}`, `worktrees::create_worktree`, `open::{resolve_worktree_dir, open_worktree_shell}` | Keep all | "uses the process registry; use the `_at`/`_in` form or the Opener". |

Sums: 27 + 35 + 7 + 3 + 4 + 3 + 1 + 2 + 8 = 90. R18's `std::env::var`/`var_os` ban is added to this file by doc 01.

### brand::pick sites (20)

Doc 09 deletes the brand module; W2-13 replaces each `pick(preview, main)` with a plain literal so nothing depends on it. A string never says "preview", "sandbox", "sign-off", "permission" or names a Settings switch.

| Const (file) | Result |
|---|---|
| `READ_ONLY_NOTE` (`app/src/board/inspector.rs`) | Deleted with `tasks_writable` and the read-only inspector branch (`board/mod.rs`). |
| `SWAP_CANCELLED` (`app/src/pane_overlay_store.rs`) | "swap cancelled in Keitora" |
| `SWAP_NO_WINDOW` (same) | "Keitora has no window to confirm a swap in" |
| `SWAP_NOT_WAITING` (`backend-api/src/backend.rs`) | "the swap is no longer waiting for Keitora" |
| `OWN_SHELL` (`flows/drive_live.rs`) | "shell" |
| `NO_AGENT_TO_WAKE` (same) | "no agent runs in the worktree: run `keitora wake` first" |
| `NO_LIVE_RELAUNCH` (same) | Renamed `NO_AGENT_LAUNCH`: "Keitora can't launch agents on this platform" (fires only where the live flows are absent, i.e. off Windows). |
| `NO_SWAP` (`flows/drive_serve.rs`) | "Keitora can't swap on this platform" |
| `LEFTOVER` (same) | "Keitora restarted before this finished" |
| `NO_CONFIRMER` (`flows/drive_swap.rs`) | "Keitora can't confirm a swap in this window" |
| `NOT_REPAIRED_CLI` (`health.rs`) | "this build doesn't own the keitora on PATH" |
| `FILL_NOT_SHOWN` (`hooks.rs`) | "Keitora fills hooks only in the project it shows" |
| `NOT_REPAIRED_READ_ONLY`, `NOT_REPAIRED_NO_SERVE` (`health.rs`) | Deleted with `RepairHome`. |
| `FILL_NOTHING` (`hooks.rs`) | Deleted with `HookPolicy::Nothing` (its 7 uses are the `Nothing` branches). |
| `NO_DATA_DIR` (`launch.rs`) | Deleted with `launch.rs` (a missing data folder is a `RunSettings` resolution error, doc 01). |
| `LIVE_REGISTRY_READ_ONLY`, `LIVE_SETUP_NEEDS_SIGNOFF` (`real.rs`), `LIVE_REMOVAL` (`setup.rs`), `LIVE_TASKS_REFUSAL` (`tasks.rs`) | Deleted with their refusals. |

The other `pick` calls (`theme.rs`, 16 colour pairs) and `THE_APP`, `IS_MAIN`, `writer_version`, `managed_dir(BRAND)` belong to doc 09.

### Guard shrink, #234, #235 (W5, before W4's move)

By the dead-code rule most of `flows/guard.rs` leaves in W2-10 (the sandbox methods, the fake-hash vet, `FlowHome::Sandbox`). What W5 owns:

**`flows/guard.rs` end state** (about 800 lines with tests, from 1817): agent vetting (`vet_live_codex`, `LiveFlows`), the flow env (`SYSTEM_VARS`, `LIVE_CHILD_VARS`, `live_child_env`), the writer gate (`live_paths`, `drive_db`) and the Antigravity launch rules (`update_program`/`update_line`, `LIVE_UPDATE_STEMS`). W5-2 deletes whatever W2 left unreachable and adds a scan test (`the_flow_guard_names_no_sandbox_item`) over `guard.rs` that fails on `Sandbox`, `sandbox`, `fake` and `FAKE`.

**`gpui/terminal/src/sandbox_server.rs`** (2421 lines) loses `classify_sandbox`, `classify_for(.., AgentGrammar::Sandbox)`, the sandbox profile (`sandbox_profile_env`, `SANDBOX_SHELL_KEYS`, `SANDBOX_PANE_SYSTEM_VARS`, `REAL_ACCOUNT_VARS`, `SERVER_DIR_VARS`, `SandboxHome::server_dirs`), the `cleared` env branch of `server_command`, `HomeScope::Sandbox` (so `HomeScope` becomes one struct: gate, agents, allowed lanes; `LiveAgents` no longer optional), `AgentGrammar` (`Live` only, so the enum is deleted and `quoted` takes no grammar), `LivePanes::Inert`, and `SandboxHome::new`. `SANDBOX_SYSTEM_VARS` becomes `SYSTEM_VARS`. `PANE_ENV_CARRIER` stays a constant until W4 turns it into the R8 setting. W4 then moves what remains. Terminal tests: `sandbox_server/tests.rs` sandbox cases are deleted, live cases stay; `tests/live_agents.rs` stays.

**#235** is closed in W2-9 (the deps service and settings writes are the only path: `settings.rs` `SANDBOX_ONLY`/`WRITES_SANDBOX_ONLY`, `setup.rs` `Setup`, `drawer.rs` `keep_inside` are gone). W5-2 only pins it with a scan test, `no_settings_call_is_refused_for_being_off_a_sandbox`, over the backend's `src/` for `SANDBOX_ONLY`/"needs a sandbox".

#### The #234 gate decision (W5-3)

**Problem.** `live_gate::provably_down` asks `LiveReads::stock_herdr_running`, a whole-machine process snapshot (`winproc::for_each_process`, file name only). Any `herdr.exe` in any home (a stock herdr the user runs elsewhere) makes the old herdr "not provably down", so the lane falls into `lane_clear`, finds no markers, and is refused ("the live herdr isn't running, so its sessions can't be checked").

**Function.** In `gpui/terminal/src/live_gate.rs` (module `keitora_terminal::live_gate`):

```rust
/// Whether Keitora's old herdr (the stock herdr the retired desktop app ran in the Keitora home) is provably down.
pub fn old_herdr_is_down(r: &dyn LiveReads) -> bool
```

Inputs, all read through `LiveReads` and nothing else: `pipe_probe()`, `markers()`, `process(pid)`. Output: `true` only when all hold:
1. `pipe_probe() == PipeProbe::Absent` (the old home's API pipe is not there; `Present` and `Other(_)` are doubt);
2. no marker (api or client) names a process that is alive and whose image is a stock `herdr.exe` (`is_herdr_image`). A missing marker, a dead process, a reused PID that is another program, or a process this reader cannot open each count as "does not name a live herdr".

A `herdr.exe` that no marker names (another home, a stock herdr elsewhere) is never consulted, so it is ignored. `LiveReads::stock_herdr_running`, its trait default, `RealLiveReads::stock_herdr_running`, `FakeLive.stock_running`, and the `winproc::for_each_process` use in this module are deleted.

`lane_gate(r, worktree)` (renamed `clear_after_cutover`, W2-2) calls it: `old_herdr_is_down` returns `Ok(LaneFacts { server: None, pane_count: 0 })` with no herdr call; otherwise `lane_clear` (steps 1-5 against the old herdr, an empty pane list passes). `ExclusiveFacts` is renamed `LaneFacts`. `RealLiveReads::new(keitora_home: &Path, pinned_exe: Option<PathBuf>)` takes the Keitora home from `RunSettings` instead of `std::env::vars_os()` (R18); `HerdrTarget::live_with` takes the same.

**Residual risk.** An old herdr that is mid-start (process up, pipe and markers not yet written) reads as down for those seconds. The Tauri app that started it is gone after the cutover (D7), so only a hand-started old herdr can race; accepted, noted for the gate.

**Test table** (`gpui/terminal/src/live_gate_tests.rs`, over `FakeLive`, whose `process` field becomes `processes: Vec<(u32, ProcessFacts)>`, a process table):

| Test | Asserts |
|---|---|
| `a_stock_herdr_in_another_home_is_ignored` | table holds a `herdr.exe` at an unrelated PID; pipe absent; no markers: the gate is clear with 0 herdr calls |
| `a_stock_herdr_in_another_home_does_not_hide_a_running_old_herdr` | the same table plus a healthy old herdr (markers, process, pipe): the gate runs the five steps and refuses a pane in the worktree |
| `a_marker_naming_a_live_stock_herdr_is_not_down_even_with_its_pipe_gone` | api marker's PID is a live `herdr.exe`, pipe absent: not down |
| `the_client_marker_alone_naming_a_live_herdr_is_not_down` | api marker absent, client marker's PID is a live `herdr.exe`, pipe absent: not down |
| `a_pipe_that_is_there_or_unprobeable_is_not_down` | `Present` and `Other(5)` with no markers: not down |
| `a_marker_naming_a_dead_or_reused_pid_is_down` | dead process, process that is another program: down |
| `a_provably_down_old_herdr_leaves_the_lane_clear_with_no_call` | (renamed from the after-cutover test) clear, 0 calls, `server: None` |
| `a_running_old_herdr_with_a_pane_in_or_above_the_worktree_refuses` | (renamed) pane in the worktree and above it refuse; panes elsewhere pass with their count |
| `a_started_server_is_logged_with_its_pid_home_and_pipe` | in `sandbox_server/tests.rs`: `started_log_line(&Started, &SocketPaths)` names the PID, the home and the pipe |

**Managed-server start log.** `SandboxServer::start` (the single spawn point, `spawn_and_verify`) logs one line through the `log` crate after the server verified: `log::info!(target: "keitora::server", "{}", started_log_line(..))`. `started_log_line(started: &Started, sockets: &SocketPaths) -> String` is pure and is what the test above checks. The terminal crate gains `log = "0.4"` (already used by the app, which routes it to its log file).

**Where it lives at W5 and W4.** At W5: `gpui/terminal/src/live_gate.rs`, `live_fake.rs` (cfg(test) fake) and `live_gate_tests.rs`. W4 moves the three files unchanged to `crates/keitora-live/src/server/live_gate.rs`, `live_fake.rs` and `live_gate_tests.rs` (doc 04 names the module `keitora_live::server` but not these files; this fixes them), and `RealLiveReads`/`autorun` with them; `FILETIME_UNIX_EPOCH` and the `isolated::{Marker, PipeProbe, ProcessFacts, SocketPaths, is_herdr_image}` types it uses move to the same module tree (`keitora_live::server::isolation`) in W4.

### W5 commits

| # | Commit message | Content |
|---|---|---|
| W5-1 | `refactor(terminal): remove the sandbox server profile` | The `sandbox_server.rs` deletions above, renames, and their tests. |
| W5-2 | `refactor(backend): hold the flow guard to the rules every run uses` | Leftover cleanup in `guard.rs`, the guard scan test and the #235 scan test (`no_settings_call_is_refused_for_being_off_a_sandbox`). If W2-10 left nothing to clean, the commit holds just the two scan tests. |
| W5-3 | `fix(terminal): ignore herdr processes of other homes in the live gate` | `old_herdr_is_down`, `LaneFacts`, `RealLiveReads::new(keitora_home, ..)`, fake and tests above. |
| W5-4 | `feat(terminal): log managed server starts` | `started_log_line` and the `log` call, with the test. |

## Interfaces with other docs

- Needs [01-run-settings.md](01-run-settings.md) first (W1 before W2): `Home::new(&RunSettings)` and the helpers that take settings. Doc 01 must also provide `ubt_log`, `scan_processes`, `claude_projects`, `agy_state_dir` and the herdr binary as settings, and the keitora home for the live gate. `DataLayout` is added by W2-0 under `keitora_core::run`; doc 01's module layout must leave `run/layout.rs` free.
- Needs [03-test-home.md](03-test-home.md): the seeders and rails move out of `sandbox.rs` to W3, tests are re-pointed to Test homes in the same commit that removes a mode family, and the fake agents' own containment check lands before W2-8 deletes `ResolvePolicy`.
- Provides to [04-server-and-sessions.md](04-server-and-sessions.md): W5 must land before W4's move; `sandbox_server.rs` loses the sandbox parts, then W4 moves what remains. The live gate's three files and their W4 destination are named above. `SandboxHost` (`focus/sandbox.rs`) is untouched by W2 apart from `Plan`.
- Provides to [10-parity-and-cleanup.md](10-parity-and-cleanup.md): the newly enabled operations (set active and reorder, remove project, diff base, legacy import and worktree removal, task DB create and migrate, `RequestPass`, deps install and upgrade, settings writes) each have a test in the commit that enables them (W2 table); doc 10 keeps the checklist and the UI confirms.
- Provides to [05-surfaces-and-demo.md](05-surfaces-and-demo.md): `home_dir` becomes a Run setting, `tasks_writable` is deleted with its call sites (backend, trait, mock, board), and the layout (R3, `DataLayout`) stays frozen for all docs.
- Provides to [08-harness.md](08-harness.md): `session-smoke` and `screenshot` stay in the CLI after W2-12, taking the Run-settings home flag instead of `--sandbox`; the harness moves them (W9 is after W2).
- Provides to [09-layout-tauri-preview.md](09-layout-tauri-preview.md): the 20 `brand::pick` constants are already plain literals, so deleting `brand` there is mechanical.
- The `keitora-cli/src/main.rs` match on `ResolveError::{Unconfigured, OutsideSandbox}` is touched in W2-8.

## Validation

- Delete only tests that assert sandbox, sign-off, Shared-gate or preview behaviour (`off_*_still_refuses`, `backend/tests/signoff_sites.rs`) (R17); re-point real-path suites to Test homes (list in [03-test-home.md](03-test-home.md)).
- Remove one mode family at a time (the W2 table), moving its tests to Test homes in the same commit.
- Keep `registry_round_trips_at`, now called from `State::registry_for_write`.
- The #234 gate decision is a pure function, tested over a fake process table, with the behaviour-named tests in the W5-3 table. No task IDs appear in names, comments or commits.
- The macOS build must compile and its unit tests must pass in CI (non-Windows platforms run the same path).
- Each newly enabled operation gets a test through its Surface on a Test home in the commit that enables it (see [10-parity-and-cleanup.md](10-parity-and-cleanup.md)).
- Every commit builds and runs the touched crates' tests.
- After W2-13: `git grep -nEi 'sandbox|signoff|sign-off|LiveOptIns|LivePermissions' -- gpui/backend gpui/app gpui/model crates/keitora-tasks/src/config.rs` shows only test-support and doc references (the fake agents and Test home crates keep their own names until W10). `clippy.toml` has 87 entries.
- Before staging, these must all pass:
- `cargo test --workspace`
- `cargo clippy --workspace --all-targets -D warnings`
- the main-identity CI configuration
- the slim `yarn test`
- The app is smoke-launched on a Test home, both directly and through the harness screenshot path. Nothing is launched against the user's live home without asking.
- The real-path suites are Windows-only: `live_flow_tests`, `live_agents` and `live_canary` effectively run only on Windows. macOS and Linux CI cover compile and unit tests.
- Plan docs may name task numbers, but no task IDs may appear in code, test names, comments or commit messages (AGENTS.md).

Machine-safety rules (the user runs a live herdr and Keitora alongside). Every build or test lane must:
  - strip `HERDR_*` and scratch `XDG_*`
  - set TMP/TEMP to `D:/scratch/<lane>-tmp`
  - run the fork suite with `NoDefaultCurrentDirectoryInExePath=1`
  - build only after a quiet minute (no UBT/cl.exe/link.exe)
  - never batch-kill keitora or herdr
  - never copy system binaries
  - never touch `%APPDATA%\keitora\keitora.toml`
  - never launch against the live home without asking

## Ordering

Implementation order as given in the proposal (R19):

5. **W2 + W3, suite by suite**: remove one mode family at a time (W2-0 to W2-13 above), moving its tests to Test homes in the same commit. The layout stays frozen (R3).
6. **W5**: guard and server shrink, #234, #235 (W5-1 to W5-4 above).

Sequencing turns these into stage files and may re-cut boundaries. The constraints that must hold:
- W1 before W2.
- W5 before W4.
- W7 → W8 → W6.
- R16 before src-tauri is deleted.
- Inside W2: W2-0 first; sign-off families (W2-3 to W2-7) before sandbox families (W2-8 to W2-12); W2-13 last. The fake agents' containment check (doc 03) before W2-8.

## Singletonize notes

Calls made while hardening this doc. Each is: call / source checked / choice.

1. **Family order: sign-offs first, sandbox second.** Checked: `real.rs` (`Home` predicates all read `permissions` and `sessions.mode`), the test files per family. Choice: sign-offs die first, so each test is edited once (live-path tests when their token dies, sandbox tests when their mode dies). W2-0 is additive so the first re-pointed test has a `Home::new` to call.
2. **The live smoke and the read-only live home are modes too.** Checked: `launch.rs` (`choose_live_smoke`, `choose` with `live_home`), `Home::live_smoke`, `Home::live`, `GatePolicy::Strict`, `cli.rs` (`live --read-only`, `--live-home --lane`). The earlier text did not list them but "six constructors" includes them. Choice: deleted in W2-1; the smoke runs on a Test home via the harness.
3. **`session-smoke` and `screenshot` cannot leave the CLI in W2.** Doc 08's harness (W9) lands after W2. Choice: W2-12 swaps `--sandbox DIR` for the Run-settings home flag and leaves the commands in place. (Cross-doc conflict with the earlier wording "moves to the harness".)
4. **#235 is closed in W2-9, not W5.** Checked: `settings.rs` builds `DepsService` only in the `Tools::Sandbox` arm, so deleting that variant needs the replacement in the same commit or deps would be unavailable between W2 and W5. W5-2 pins it with a scan test.
5. **Dead-code rule moves most of the guard shrink into W2-10.** `-D warnings` forbids leaving `vet_file`/`sha256`/`FlowHome::Sandbox` unused. W5 keeps the terminal crate's server shrink (public items, no warnings) and the leftover guard cleanup.
6. **Dispatch gate.** Checked: `tasks.rs` (`dispatch_gate`, `live_dispatch_gate`, `takes_live_request`), `live_dispatch_gated.rs` (the real-server test already asserts that bare-shell lanes keep their rows). The doc said to delete `live_dispatch_gate`. Choice: it folds into one gate (its logic wins) because typing into a bare shell executes the text; the sandbox "stale" branch is what goes. Risk: a Test home's fake agent must show as the pane's foreground image equal to the registry CLI path; doc 03's rails and launcher assert that.
7. **Task DB migrate.** The earlier text said "migrate allowed except existing.rs's refusal when an older CLI could be locked out", which has no testable condition. Choice: migrate only when this build owns the managed CLI (`owns_cli`); otherwise the schema refusal stays. Risk: dev builds never migrate (they refuse with the reworded message).
8. **clippy.toml.** Checked all 90 entries. 87 stay because the registry funnel and the process-resolution bans are real hazards, not coexistence; 3 `keitora_lib` entries are inert (the crate is src-tauri's) and go.
9. **brand::pick.** 20 sites counted by `git grep`; 9 are deleted with their refusals and 11 become one literal. `NO_LIVE_RELAUNCH` and `NO_SWAP` survive only for platforms without the live flows (the flows are `cfg(windows)`), so their text says "on this platform". `writer_version` and `THE_APP` are doc 09's.
10. **status.db.** `OpenMode::NeverDelete` and `open_or_standby` have no other caller (src-tauri uses none); both go. The snapshot TTL now applies to the one mode.
11. **Hook policy.** Hooks always write; the shown-project rule (`FILL_NOT_SHOWN`) stays as a hazard rule. `HookGrant` is a mint-only token for the real-projects home and goes with the sign-offs.
12. **Relaunch order in the single session path.** Create the new shell pane first (live gate refusal leaves the lane intact), then close the old pane and reset the hook row, then run the agent. Checked against `sessions/mod.rs`: the agent runs in a later step than pane creation, so the reset still happens before the new agent can write.
13. **#234.** Checked `live_gate.rs`, `winproc.rs` (the snapshot carries only the image file name, not the home), `herdr.rs` (`HerdrTarget::live_with` reads the process env). Because a process cannot be attributed to a home cheaply, the fix drops the whole-machine snapshot instead of filtering it: the old herdr's own pipe and markers are the evidence. Residual mid-start race (noted above).
14. **`DataLayout` placement.** The earlier text said the constants "move and get neutral names" without a destination. Choice: `keitora_core::run::DataLayout`. Needs doc 01 to leave `run/layout.rs` free.
15. **`SandboxUpdatePane` → `AgentUpdatePane`, `SANDBOX_SHELLS` → `UPDATE_PANE_SHELLS`.** Names were left open ("the agent-update pane", "the shells an update pane may open").
16. **Doc references corrected.** `choose_live_projects` and `SIGNOFF_REFUSED` are in `gpui/backend/src/launch.rs`, not app `real_projects.rs`; `ResolveError::Unconfigured` is also sandbox-only (delete it and the `sessions/mod.rs` arm); `SANDBOX_SYSTEM_VARS` lives in the terminal crate (the `guard.rs` line is a re-export); `LIVE_LANES_NEED_RELAUNCH*` live in `gpui/model/src/recovery.rs` and are used by `sessions/recovery.rs` and the banner tests; line numbers replaced by symbols.

**R-calls.** None found factually wrong. R3, R13, R15 and R17 were checked against the code and hold (`Sessions::server_id` is the herdr home; the drive baseline carries `server`; `no_live_writer` fails closed on another schema).

**Open risks.**
- W2-4 and W2-9 enable writes on the user's home; R4/R5/R7 (docs 01 and 03) are the guard. W2-3 to W2-9 must not land before those rules are in.
- The relaunch reordering (note 12) and the dispatch gate fold (note 6) are behaviour changes that the Windows-only real-path suites must cover; CI on macOS and Linux only compiles them.
- `sessions/tests.rs` (213 mentions) is the largest re-point; W2-11 may need the "move, then delete" split.

> **Reconciled:** where this doc conflicts with [00-overview.md § Cross-doc reconciliation](00-overview.md#cross-doc-reconciliation-singletonize-authoritative), the overview rulings (X1–X16) win.
