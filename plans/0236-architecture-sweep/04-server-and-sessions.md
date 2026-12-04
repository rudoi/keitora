# 04 Server and sessions (W4)

## Goal

One herdr server for the user's home: detached, adopt-or-own, owned by `keitora-live::server`. Session->Pane ownership moves into `keitora-live`, with a single recovery driver and a pane source handle for the UI. `keitora-terminal` stops spawning processes (zero `Command::new`).

## Context

| # | Question | Decision |
|---|---|---|
| D5 | Agents under test | Use the real launch path: Fake agents sit on the configured CLI path or PATH. Hash vetting, the sandbox grammar and the sandbox pane profile leave production. |
| D9 | Crate names | Domain names under `crates/`. No `gpui` or `ui-backend` in any name. |

Refine-pass calls this doc implements (the decision text is final; the mechanics below are specified here).

| # | Call | Why / source |
|---|---|---|
| R2 | **One herdr server for the user's home: detached, adopt-or-own.** Built from `managed.rs`'s lifecycle plus `sandbox_server.rs`'s typed verbs and ownership checks. | Real projects run today on `SandboxServer`'s kill-on-close Job. Behaviour change: real-project panes outlive the app. Lands in its own commit with a Test-home smoke. See "Singletonize notes" for the re-adoption gap R2 needs closed. |
| R3 | **On-disk layout unchanged.** `live-herdr\` (resume.db, `sessions.json`), `drive-claims.txt`, state files, first-run targets keep their paths; only constants move and get neutral names. | `server_id()` is the herdr home path, stamped into drive baselines (`crates/keitora-tasks/src/drive.rs`, the `server` baseline field). |
| R8 | **Pane env source is a Run setting** (`PaneEnv::{Stock, Process}`, from `KEITORA_PANE_ENV` in `main`). The server owner re-sets the fork's carrier from it after the scrub. | `sandbox_server.rs` sets the carrier today only on the sandbox path. |
| R9 | **All server code moves into `keitora-live::server`.** `keitora-terminal` keeps the terminal model, render state, source traits and attach protocol. The perf fork (`isolated/`) and `scratch` go to the harness. | Three owners today: `managed.rs`, `sandbox_server.rs`, `isolated/`. |

## Verified starting point

Paths are relative to `gpui/` unless they start with `crates/`. After W10a they live under `crates/keitora-*` (package names keep their old names until W10b); this doc uses the pre-W10a paths because W4 lands first.

| Today | Role | Fate |
|---|---|---|
| `terminal/src/managed.rs` (`ManagedHome`, `Call`, `ChildBook`, `ManagedOps`/`RealOps`, `ensure`, `stop_for_update`, `still_ours`, `Ensured`, `ManagedError`, `socket_for`, `parse_status`) | Detached adopt-or-own lifecycle with markers; no Job | Moves to `server/lifecycle.rs` (+ `server/ops.rs`) |
| `terminal/src/managed/unix.rs` | Unix process-image / signal ops | Moves to `server/ops/unix.rs` |
| `terminal/src/sandbox_server.rs` (`SandboxHome`, `SandboxServer`, `SandboxOps`, `SandboxCall`, `AgentGrammar`, `LiveGate`, `GatePolicy`, `LiveAgents`, `CliDir`, `LivePanes`, `check_pane_env`, `vet_live_agent`, `sandbox_profile_env`, `PaneProcessInfo`) | Typed verbs, ownership, Job start, agent vet, gate | Split (see module tree). Sandbox-only parts are deleted by W5 first. |
| `terminal/src/sandbox_server/tests.rs`, `tests/live_agents.rs` | 96 unit tests + live-agent suite | Follow the code they test; renamed to behaviour names |
| `terminal/src/live_gate.rs` (`LiveReads`, `RealLiveReads`, `live_server`, `exclusive`, `clear_of_live_panes`, `clear_after_cutover`, `autorun_clear`) | Stock-herdr / live-pane checks | Moves to `server/gate.rs`, trimmed to what survives W5 |
| `terminal/src/job.rs` (`create_kill_on_close`) | Windows Job | Moves to `server/job.rs` |
| `terminal/src/herdr.rs`, `terminal/src/allow.rs` (typed herdr verbs, `HerdrEnv`, `OwnedPanes`) | Typed CLI + allowlist | Move to `server/herdr.rs`, `server/owned.rs` |
| `terminal/src/winproc.rs` | Windows process helpers | Moves to `server/winproc.rs` |
| `terminal/src/source/scratch.rs` (`OwnedPort`, `fixed_ports`, scratch driver) | `OwnedPort` is the allowlisted `StreamPort` | `OwnedPort` moves to `server/owned.rs`; the scratch driver moves to the harness (W9) |
| `app/src/focus/sandbox.rs` (`SandboxHost` struct; `impl SessionHost` / `impl PaneIo` further down) | Real `SessionHost` + `PaneIo` adapter | Moves to `keitora-live` as `LiveHost` (`live/src/host.rs`) |
| `app/src/focus/managed.rs`, `managed_recovery.rs` | App-side managed boot + a second recovery driver (`NoResume`, only for `<data>\herdr`) | Deleted. Boot is `Server::ensure`; recovery is the backend driver |
| `app/src/focus/session_source.rs` (`SessionPaneSource`, `ATTACH_WAIT`, `lane_key`) | Binding wait over `SessionMap` + `StreamPort` | Becomes `PaneSource` in `keitora-surfaces` |

## Design

### Module tree of `keitora-live::server`

```
crates/keitora-live/src/server/
  mod.rs          pub use of the public surface below; no logic
  settings.rs     ServerSettings, ServerLife, PaneEnv (built by keitora-run from Run settings; see 01)
  paths.rs        ServerPaths: home, bin, config, socket, pipe, log dir, markers (was ManagedHome + SandboxHome's path methods)
  lifecycle.rs    Server::ensure / adopt / own / stop; Ensured; ServerError
  ops.rs          ServerOps trait + RealOps (process image, start time, pipe pid, kill, spawn); ops/unix.rs
  job.rs          kill-on-close Job (Windows); no-op shim elsewhere
  herdr.rs        typed verbs over the herdr CLI (was terminal/src/herdr.rs), HerdrEnv
  owned.rs        OwnedPanes, OwnedPort (allowlisted StreamPort)
  verbs.rs        Server::{list, create, run_agent, send_text, paste_chunk, send_keys, read, process_info, close, stream_port, exit_signal}
  agent.rs        agent vet + launch grammar (was AgentGrammar/vet_live_agent/agent_pane_path), CliDir
  gate.rs         ServerGate: the stock-herdr / live-pane checks that survive W5
  winproc.rs      Windows process helpers
```

Everything is `pub(crate)` except what `keitora-live` itself and `keitora-app` (via `keitora-run`) need: `Server`, `ServerSettings`, `ServerLife`, `PaneEnv`, `ServerPaths`, `Ensured`, `ServerError`, `ServerOps` (so tests inject a fake), `OwnedPort`.

`Server` replaces both `SandboxServer` and the `managed::ensure` free function:

```rust
pub struct Server { /* paths, ops, owned: OwnedPanes, settings */ }
impl Server {
    pub fn new(settings: ServerSettings, ops: Arc<dyn ServerOps>) -> Server;
    pub fn ensure(&self) -> Result<Ensured, ServerError>;     // adopt-or-own
    pub fn stop(&self) -> Result<(), ServerError>;            // ownership-checked stop
    pub fn status(&self) -> Result<ServerStatus, ServerError>;
    pub fn owned(&self) -> &OwnedPanes;
    pub fn adopt_panes(&self, saved: &[SavedPane]) -> AdoptReport; // see re-adoption
    // verbs.rs: list, create, run_agent, send_text, paste_chunk, send_keys, read,
    //           process_info, close, stream_port, exit_signal
}
pub enum Ensured { Adopted { pid: u32 }, Started { pid: u32 } }
```

### Merged lifecycle

`Server::ensure` is `managed::ensure` with `SandboxServer::start`'s checks folded in:

1. Resolve `ServerPaths` (home, pipe, markers). Refuse a home outside the Run settings' roots only where 02 specifies; no sandbox policy lives here.
2. **Adopt** when the pipe answers and all ownership checks pass: pipe owner pid is alive; its image equals the bundled `bin` (case-insensitive path equality, as `still_ours`); its start time matches the marker; the marker files in `home` agree. Result `Ensured::Adopted`. A server that fails any check (for example a stock herdr, or one running another image) is never adopted and never killed: `ensure` returns `ServerError::NotOurs` and the app shows the existing dependency/doctor message.
3. **Own** otherwise: scrub env (`KEITORA_*`, `GIT_*`, `HERDR_*`), re-set the pane env carrier from `PaneEnv` (R8), write config, spawn.
   - `ServerLife::Detached` (the production default; `KEITORA_SERVER_LIFE` unset): spawn with `DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP | CREATE_BREAKAWAY_FROM_JOB` (existing `managed` flags). **No Job.** Unix: `setsid`.
   - `ServerLife::KillOnClose` (tests and harness lanes, set by test-support launchers and `ServerSettings::for_tests`): spawn suspended, assign to a kill-on-close Job (`server/job.rs`), resume. The Job object is held by `Server` and closed in `Drop` and on `stop`.
4. Wait for the pipe, record markers, return `Ensured::Started`.

`Server::stop` = `stop_for_update` + `SandboxServer::stop`: re-run the ownership checks (`still_ours`) immediately before every kill, never kill by image name, close the Job if held, remove markers, return `ServerError::NotOurs` instead of killing a foreign pid. `stop` never runs on app quit unless the user chose "stop" (below).

**Quit semantics.** Closing the app with `ServerLife::Detached` leaves the server and panes running ("keep"), which is the default and matches the glossary. The quit dialog's "stop" option calls `Server::stop` after the session driver records `stop_intended`. `KillOnClose` runs always stop on drop.

**First run.** The first-run import's file writes (`app/src/shell/first_run.rs`) move into `keitora-live::first_run`, taking a `ServerPaths` instead of `LiveShellLayout`. `LiveShellLayout` (in `model/src/signoff.rs`) is deleted by W5; its constants become `ServerPaths::{herdr_home, resume_db, flags_path, drive_claims}` with unchanged values (R3).

### Re-adoption: the gap R2 must close

Ownership (`OwnedPanes`) is in memory per process, and `sessions.json` holds no pane ids. A detached server therefore survives the app, but a restarted app would see its panes as foreign and either orphan them or create duplicates. W4 closes this inside the R2 commit:

- Flags file v2: each flag entry gains `pane: Option<SavedPane>` where `SavedPane { pane_id: String, workspace: String, generation: u64, agent_pid: Option<u32> }` (`backend/src/sessions/flags.rs`, `FlagStore`). v1 files load with `pane: None`.
- `Server::adopt_panes(saved)` lists panes on the server, and for each saved pane that still exists with a matching `pane_id` inserts it into `OwnedPanes`. Panes on the server but not in the flags are not adopted (they are not ours).
- The recovery executor's `reconcile` returns `ReconcileOutcome::Adopted` when every flagged session's pane was re-adopted (bindings keep their generation; no resume), and `NewGeneration` per session otherwise (existing resume path). `HostStatus` gains `how: Ensured` so the machine knows `Started` (nothing to adopt) versus `Adopted`.
- Tests: `restart_adopts_panes_recorded_in_flags`, `foreign_pane_is_not_adopted`, `v1_flags_load_without_panes`, `lost_pane_falls_back_to_new_generation`.

### Session host and one recovery driver

`LiveHost` (`keitora-live/src/host.rs`) is the real `SessionHost + PaneIo` adapter, moved from `SandboxHost` and rewritten over `Server` verbs. `FakeHost` (`backend/src/sessions/fake.rs`) remains the second adapter, and a shared contract test (`sessions_host_contract`) runs against both.

**The surviving driver is the backend's** (`keitora_core::recovery::driver` + the backend's `GpuiExecutor`, running over `LiveHost`). `app/src/focus/managed_recovery.rs` (`ManagedLink`, `ManagedExecutor`, `RecoveryFeed`, `NoResume`) and `focus/managed.rs` are deleted. The app learns recovery state only through events:

- `Event::DaemonStatus` (server up/adopted/started/stopped), `Event::SessionsChanged`, `Event::DaemonRecovery(RecoveryPayload)` — all already folded by the store (`model/src/recovery.rs`: `pane_recovery_state_of`, `FocusShell::push_daemon`). Non-Healthy phases already drive the per-pane overlay, so no new event type is needed.
- The exit watcher the app's `watch_exit` provided (a pid exit callback) moves into `Server` as `exit_signal()`; the backend driver consumes it to enter the `Restarting` phase. The `holds_panes(phase)` helper moves next to `pane_recovery_state_of` in `model/src/recovery.rs`.

### Pane source handle

Name: `PaneSource` (crate `keitora-surfaces`; trait `PaneSourceHandle` is not introduced; the type is a concrete struct so the Demo world and live share it). It is what `SessionPaneSource` becomes, with the host-specific parts behind two small traits so `keitora-surfaces` depends on neither `keitora-live` nor `keitora-terminal`:

```rust
// keitora-surfaces
pub trait BindingFeed: Send + Sync {            // implemented by live (SessionMap) and demo
    fn binding(&self, lane: &str) -> Option<PaneBinding>;   // { pane_id, generation }
    fn changes(&self) -> async_channel::Receiver<()>;
}
pub struct PaneSource { /* feed: Arc<dyn BindingFeed>, port: Arc<dyn StreamPort>, timer: Arc<dyn Timer>, wait: Duration */ }
impl PaneSource {
    pub fn new(feed: Arc<dyn BindingFeed>, port: Arc<dyn StreamPort>, timer: Arc<dyn Timer>) -> PaneSource;
    pub fn with_wait(self, wait: Duration) -> PaneSource;      // default ATTACH_WAIT = 15 s
    pub fn attached_gen(&self, lane: &str) -> Option<u64>;
}
// implemented by PaneSource
impl TerminalSource for PaneSource { /* attach/read/write/resize by lane key; binding wait with timeout */ }
```

- `port` handed to `PaneSource` by `keitora-live` is an `OwnedPort` over `Server::stream_port()`, so every call is allowlisted.
- `StreamPort`, `TerminalSource`, `Timer` are the existing keitora-terminal/backend-api traits; if `Timer` (`backend-api/src/timer.rs`) is not reachable from `keitora-surfaces`, W4 moves it into `keitora-surfaces` and re-exports from the old path (no behaviour change).
- The Sessions Surface exposes `fn pane_source(&self) -> Arc<PaneSource>`. The app's terminal view (`focus/terminal` views) takes `Arc<dyn TerminalSource>` from it and no longer imports `keitora_ui_backend::sessions::{Binding, SessionMap}` or `locks::lock` (a local `lock()` helper replaces the latter).
- Demo world implements `BindingFeed` with a static map and a `StreamPort` that replays a canned stream (see 05).

### What `keitora-app` keeps

Outside `main`, only UI-side terminal modules: render, source, keys, paste, selection, links, search, clip_image, file_drop, wheel, fit. `session_smoke.rs`, `focus/isolated.rs` and the perf parts of `focus/drive.rs` move to the harness (W9; the harness lib `tools/keitora-harness` is created in W4's first commit so the fork and scratch have a home before `keitora-terminal` stops depending on them).

### Installer path after the change

`keitora-gpui --stop-managed-server` (`app/src/cli.rs`, `stop_managed_server`; today `focus::managed::stop_installed`) becomes `keitora_live::server::stop_installed(settings) -> i32`:

- Builds `ServerSettings` from Run settings (default home = the live server's `<data>\live-herdr\herdr`; `--herdr-patched-bin` still pins a dev bin), not from the old `<data>\herdr` home. This fixes a latent mismatch: the old flag stopped a different home from the one the live server used.
- Calls `Server::stop`, which needs no Job and works on a detached server from another process (ownership checks by pipe pid, image, markers).
- Exit codes unchanged and still the NSIS contract: `0` stopped or nothing to stop, `1` runs and could not be stopped, `2` for an older build without the flag (installer.nsi: `nsExec::Exec ... --stop-managed-server`, `Abort` on `1`, both install and uninstall sections, before `RMDir /r "$INSTDIR\herdr"`).
- Because the server is now detached, the installer's stop is load-bearing: a running detached server holds `$INSTDIR\herdr\keitora-herdr.exe` open. The updater's `ManagedServer` hook (`app/src/updates.rs`) calls `Server::stop` through the same path.

## Interfaces with other docs

- Needs [02-sandbox-and-guard-removal.md](02-sandbox-and-guard-removal.md): `flows/guard.rs` and the sandbox-only parts of `sandbox_server.rs` (`SandboxHome` scope/`HomeScope`, `sandbox_profile_env`, `inert_db`, `shell_env`, `AgentGrammar` sandbox variants, `LiveSignoff`) are removed first; W4 moves only what remains. `LiveShellLayout` removal is 02's; W4 supplies `ServerPaths` to replace it.
- Needs [01-run-settings.md](01-run-settings.md): `ServerSettings`, `ServerLife`, `PaneEnv` types and their parsing in `keitora-run` (01 owns the CLI/env parse; 04 owns the types' meaning). If 01 defines them elsewhere, W4 re-exports from `keitora-live::server`.
- Needs [03-test-home.md](03-test-home.md) for the Test-home smoke and for `ServerSettings::for_tests` (KillOnClose, test pipe/home names).
- Provides to [05-surfaces-and-demo.md](05-surfaces-and-demo.md): `PaneSource`, `BindingFeed`, `PaneBinding` (in `keitora-surfaces`); server control (`daemon_*`, `stop_all_sessions`, `recovery_*`) on the Sessions Surface.
- Provides to [08-harness.md](08-harness.md): `session_smoke.rs`, `focus/isolated.rs`, perf parts of `focus/drive.rs`, `terminal/src/isolated/` (the fork) and the scratch driver; harness depends on `keitora-live::server` for `Server`.
- Provides to [09-layout-tauri-preview.md](09-layout-tauri-preview.md): the `--stop-managed-server` implementation above; moves of `gpui/packaging` paths must keep the flag name and exit codes.
- Provides to [10-parity-and-cleanup.md](10-parity-and-cleanup.md): the Sessions Surface through which the transfer preview is wired.

## Commit sequence

Each commit builds and runs the touched crates' tests. Messages are Conventional Commits with no IDs.

1. `refactor(harness): create the harness lib and move the perf fork and scratch driver into it` — `tools/keitora-harness` lib; `terminal/src/isolated/`, `source/scratch.rs` scratch driver move; `OwnedPort`/`fixed_ports` stay for now.
2. `refactor(live): add the server module with settings, paths and ops` — new `keitora-live::server` with `ServerSettings`, `ServerLife`, `PaneEnv`, `ServerPaths`, `ServerOps`; no callers yet.
3. `refactor(live): move the herdr verbs, allowlist and process helpers into the server module` — `herdr.rs`, `allow.rs` (`OwnedPanes`, `OwnedPort`), `winproc.rs`, `job.rs`; terminal re-exports removed; callers updated.
4. `refactor(live): move the managed lifecycle and sandbox server verbs into one Server` — `managed.rs` + remaining `sandbox_server.rs` become `Server`; `KillOnClose` stays the default so behaviour is unchanged; tests renamed to behaviour names.
5. `refactor(live): move the live gate and agent vet into the server module` — `gate.rs`, `agent.rs`; the single-`Command::new` structural test moves to `keitora-live::server`; `keitora-terminal` test asserts zero `Command::new`.
6. `refactor(live): move the session host into keitora-live` — `LiveHost`; `focus/sandbox.rs` deleted.
7. `refactor(live): drive recovery from the backend driver only` — delete `focus/managed.rs` and `managed_recovery.rs`; app boot calls `Server::ensure`; `holds_panes` to the model.
8. `refactor(surfaces): hand the terminal a pane source from the sessions surface` — `PaneSource`/`BindingFeed`; `session_source.rs` deleted; Demo world adapter.
9. `refactor(live): move first-run file writes into keitora-live` — `first_run`.
10. `fix(live): keep real-project panes alive across app restarts` — **R2**: default `ServerLife::Detached`, flags v2 + `adopt_panes`, `Adopted` reconcile, quit keep/stop dialog wired, `stop_installed` re-pointed. This is the only behaviour-changing commit; Test-home smoke below before staging.

## Validation

Tests (behaviour-named):
- `server`: `ensure_adopts_a_server_with_matching_image_and_marker`, `ensure_refuses_a_foreign_server`, `detached_start_uses_no_job`, `kill_on_close_start_assigns_the_job`, `stop_refuses_a_pid_that_is_no_longer_ours`, `pane_env_carrier_is_set_after_the_scrub`, `pane_env_stock_leaves_the_carrier_unset`.
- `sessions`: the four adoption tests above, `sessions_host_contract` over `LiveHost` and `FakeHost`, `recovery_reports_server_restart_through_events`.
- `pane source`: `attach_waits_for_a_binding_then_times_out`, `attach_follows_a_new_generation`, `demo_feed_and_live_feed_agree` (contract).
- `installer`: `stop_installed_returns_zero_when_nothing_runs`, `stop_installed_returns_one_when_stop_fails`, `stop_installed_targets_the_run_settings_home`.
- The structural single-`Command::new` test lives in `keitora-live::server`; `keitora-terminal` has zero `Command::new`.

Test-home smoke (Fake agents, a Test home from 03; Run settings name its own pipe/home so nothing touches the live server):
1. Launch Keitora on the Test home with `KEITORA_SERVER_LIFE` unset (detached). Open two sessions (one agent, one shell). Verify both are bound.
2. Quit with "keep". Verify the server pid is still alive (by PID) and the app process is gone.
3. Relaunch. Verify the same two panes are adopted (same pane ids, no resume, generation unchanged, scrollback intact), and typing reaches the Fake agent.
4. Quit with "stop". Verify the server pid and its panes are gone and markers are removed. Relaunch and verify sessions recover by resume (new generation).
5. Recovery: kill the server pid by PID. Verify the overlay phases show in the app through events and the sessions resume.
6. Run `keitora-gpui --stop-managed-server` with the Test home's Run settings while a detached server runs; verify exit 0 and no server. Run it again; verify exit 0 (nothing to stop).
7. Repeat steps 1-3 through the harness screenshot path.

Standing gates, before staging:
- `cargo test --workspace`
- `cargo clippy --workspace --all-targets -D warnings`
- the main-identity CI configuration
- the slim `yarn test`
- Real-path suites (`live_flow_tests`, `live_agents`, `live_canary`) are Windows-only. macOS/Linux CI cover compile and unit tests.
- No task IDs in code, test names, comments or commit messages (AGENTS.md). Plan docs may name task numbers.

Machine-safety rules (the user runs a live herdr and Keitora alongside). Every build or test lane must:
  - strip `HERDR_*` and scratch `XDG_*`
  - set TMP/TEMP to `D:/scratch/<lane>-tmp`
  - run the fork suite with `NoDefaultCurrentDirectoryInExePath=1`
  - build only after a quiet minute (no UBT/cl.exe/link.exe)
  - never batch-kill keitora or herdr; stop by PID only
  - never copy system binaries
  - never touch `%APPDATA%\keitora\keitora.toml`
  - never launch against the live home without asking

## Ordering

Implementation order as given in the proposal (R19):

7. **W4**: one server in `keitora-live::server` (R2, R9), with the Session host and recovery moved and the pane source added.

Constraints that must hold:
- W1 before W2.
- W5 before W4 (commits 2-5 assume sandbox-only code is gone).
- W4 commit 1 creates the harness lib; W9 fills it.
- W7 -> W8 -> W6.
- R16 before src-tauri is deleted.
- Commit 10 (R2) is last in W4 and is not squashed into the moves.

## Singletonize notes

| Call | Source checked | Choice |
|---|---|---|
| Module tree and which items move | `terminal/src/{managed,sandbox_server,live_gate,job,herdr,allow,winproc}.rs`, `source/scratch.rs` | `server/` module tree above. `herdr.rs` and `allow.rs` move too because `Server` verbs need them. |
| `OwnedPort` home | `terminal/src/source/scratch.rs` | The original said it is keitora-terminal's. It is defined in `source/scratch.rs`, which goes to the harness. Moved to `server/owned.rs`. |
| `SandboxHost` ref | `app/src/focus/sandbox.rs` | Original cited lines 272/358, which are the `impl` lines; the struct is earlier. Doc uses symbol names. |
| Lifecycle: Job vs detached | `managed.rs` (detached flags), `job.rs`, `sandbox_server.rs::start` | `ServerLife::{Detached, KillOnClose}`. Production default Detached, no Job. KillOnClose (Job) for tests/harness. Earlier commits keep KillOnClose so only commit 10 changes behaviour. |
| Pane source name/crate | `app/src/focus/session_source.rs` | `PaneSource` in `keitora-surfaces`, over `BindingFeed` + `Arc<dyn StreamPort>` + `Timer`. Concrete struct, shared by live and Demo world. |
| Surviving recovery driver | `focus/managed_recovery.rs`, `keitora_core::recovery::driver`, `backend/src/sessions/recovery.rs`, `model/src/recovery.rs` | Backend's. The app's driver only used `NoResume` and only for `<data>\herdr`. Events already carry state. |
| Installer path | `installer.nsi` (install and uninstall sections), `focus/managed.rs::stop_installed` | Re-point to the live server's home through Run settings; exit codes 0/1/2 unchanged. |
| Quit semantics | `shell/close.rs`, `focus/managed.rs::ManagedQuit` | Detached default keeps the server; "stop" stops it. |
| Harness lib created early | cycle: live needs the fork moved out of terminal | Created in commit 1 rather than W9. |

Open risks:
- **R2 is incomplete as written (factual gap).** Ownership is per process and flags hold no pane ids, so detaching alone orphans panes on restart. Fix: flags v2 with `SavedPane`, `adopt_panes`, `Adopted` reconcile (commit 10). R2 is kept; this adds to it.
- **R9 phasing.** "All server code moves" cannot happen before W9 moves the fork and scratch driver out of terminal without a cycle; hence the early harness lib. If 08 forbids a lib before W9, commit 1 must be deferred and commits 3-4 re-ordered behind it.
- **`ServerSettings` ownership.** 01 and 04 both define it; 04 only needs the shape above. Conflict if 01 puts it in `keitora-run` and `keitora-live` must not depend on `keitora-run`: types stay in `keitora-live::server`, parse in `keitora-run`.
- **`Timer` reachability from `keitora-surfaces`** (see Design); moving it is mechanical but touches backend-api.
- Windows-only behaviour (Job, detached flags, pipe ownership) is verified only by the Windows smoke; macOS needs a build check, not a smoke.
- The live home's current server (started by the old app under a Job) dies with the old app at update time, so the first detached start after upgrade is `Started`, not `Adopted`; expected, not a bug.
- Update flow: the updater must call `Server::stop` before replacing `$INSTDIR\herdr`; otherwise the detached server locks the exe.

> **Reconciled:** where this doc conflicts with [00-overview.md § Cross-doc reconciliation](00-overview.md#cross-doc-reconciliation-singletonize-authoritative), the overview rulings (X1–X16) win.
