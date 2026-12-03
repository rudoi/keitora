# 05 Surfaces and Demo world (W6)

## Goal

Split the 93-method `Backend` trait by Surface: one trait per Surface plus a concrete `Keitora` handle, per-Surface structs in `keitora-live` over one shared executor, a contract suite split the same way, and a Demo world (`keitora-demo`) that keeps state and scripted timing but calls shared rules instead of copying them (D3, D11). After this stage `Backend` and `RealBackend`/`MockBackend` no longer exist.

## Context

| # | Question | Decision |
|---|---|---|
| D3 | Mock backend | Shrink it to a **Demo world**: state and scripted timing, with no copied rules. Behaviour tests move toward the real code running over a Test home. |
| D11 | Extra depth in this PR | Split the model crate. Split `Backend` by Surface. Turn view orchestration into intents on the store. Move harness modes out of the shipping CLI. |

Each call was checked against the source cited. These are the refine-pass calls (made by the planner, listed for review at the gate).

| # | Call | Why / source |
|---|---|---|
| R6 | **`RunSettings` lives in `keitora-core` (`keitora_core::run`). `World` lives in `keitora-surfaces` behind its `contract` feature.** `keitora-test-home` depends on core, tasks and surfaces(contract), never on `keitora-live`. | This avoids a dev-dependency cycle: live's unit tests use test-home, so if test-home depended on live, those tests would see two copies of live's types. `World` is read mostly by the contract suite. Demo mode, screenshots and perf use the Demo's JSON scenarios, not `World` (`gpui/backend-mock/src/lib.rs`: `Scenario::from_world` is only called by the contract modules). |
| R10 | **Surfaces shape: one trait per Surface, plus a concrete `Keitora` handle struct** (`Clone`, with `Arc<dyn Sessions>`, `Arc<dyn Tasks>`, ... fields). There is one event stream on the handle. Views take only the Surfaces they use. | The `Updates` trait (`gpui/backend-api/src/updates.rs`) is already this shape, with its own contract macro. Events cross Surfaces (`route_event` in `gpui/app/src/store.rs` folds them all). An accessor trait over the bundle would be shallow, with two implementations that are only bundles. |
| R11 | **Surface grouping** follows the code (table below). Server control (`daemon_*`, `stop_all_sessions`, `recovery_*`) goes in Sessions. `home_dir` becomes a Run setting. `tasks_writable` and `tasks_revision`/`load_board` (dead) are deleted. Perf becomes one lease (`perf_watch() -> PerfLease`). Drive verbs become `drive(project, driven, DriveAction)`. Transfer/switch become one call with `TransferMode`. `ui_stub` goes (see the call below: it cannot be a Demo-only knob). | Method census: 93 methods at `gpui/backend-api/src/backend.rs` (`Backend`), verified below. |
| R12 | **Shared rules.** Store-owned refusals go into a pure `keitora_tasks::rules` module, which `sqlite_backend.rs` and the Demo both call. Seam-level rules go in `keitora-surfaces`. Core-owned wording (onboarding, deps) is asserted by the contract suite. | `keitora-tasks` is shared with the CLI, so it cannot depend on the seam crate. The Demo picks up `keitora-tasks`, which the app links anyway. |

Related decisions: D3, D11.

## Conventions used in this doc

- **Paths and crate names.** This stage runs after W10b (overview, numbered order step 12 after step 9), so names are final: `keitora-surfaces` (`surf:` = `crates/keitora-surfaces/src/`), `keitora-live` (`live:`), `keitora-demo` (`demo:`), `keitora-app` (`app:`), `keitora-updater`. Where a symbol is cited by its pre-rename home it is written `gpui/backend-api/...`, `gpui/backend/...`, `gpui/backend-mock/...`, `gpui/app/...`. Line numbers are avoided; symbols are given.
- **Starting point.** After W7 (doc 06) the wire types are in `keitora-surfaces` and view logic is in `keitora-app`; after W8 (doc 07) the rail, board and banner views call the backend only through their controllers.
- **Method names** are today's names unless this doc says otherwise. All futures are `BackendFuture<T>` (`BoxFuture<'static, Result<T, BackendError>>`); `BackendError { NotFound, Invalid, Unavailable, Failed }` and `Event` stay as they are in `surf:backend.rs`, which keeps its name and loses the trait (it is renamed `surf:error.rs` + `surf:event.rs` in the last commit, see Commit plan).

## Design

### Verified census

`git grep`-checked on this branch: 93 methods on `Backend`; 31 files under `gpui/app/src` name `dyn Backend` (plus `app_menu.rs`, `focus/session_smoke.rs`, `focus/tests/shell.rs`, `demo.rs` and `screenshot.rs`, which build a `MockBackend`/`RealBackend` directly); four contract macros generating 58 + 21 + 12 + 4 = 95 tests (the proposal's "97+6" is wrong).

| Surface | Methods today | After R11 merges | Removed |
|---|---|---|---|
| Sessions | 27 | 24, plus `pane_source` (04) = 25 | `drive_take_over`/`drive_pause`/`drive_release` -> `drive`; `transfer_worktree`/`switch_worktree_cli` -> `transfer` |
| Projects | 16 | 16 | |
| Settings | 15 | 15 | |
| Tasks | 11 | 11 | |
| AgentUpdates | 9 | 9 | |
| Diff | 7 | 7 | |
| Perf | 3 | 2 | `perf_subscribe`/`perf_unsubscribe` -> `perf_watch` |
| Updates | 8 (existing trait) | 8 | |
| Handle | `subscribe` | on `Keitora` | |
| Gone | `home_dir`, `tasks_writable`, `tasks_revision`, `ui_stub`, free fn `load_board` | | |

### The Surface traits (all in `keitora-surfaces`, one file each under `surf:surface/`)

Every trait is `pub trait X: Send + Sync`. Signatures are today's unless marked **new**.

```rust
// surf:surface/sessions.rs
pub trait Sessions: Send + Sync {
    fn sessions_list(&self) -> BackendFuture<Vec<WorktreeSession>>;
    fn worktree_activity(&self) -> BackendFuture<Vec<WorktreeActivity>>;
    fn daemon_status(&self) -> BackendFuture<DaemonInfo>;
    fn daemon_stats(&self) -> BackendFuture<DaemonStats>;
    fn daemon_recovery(&self) -> BackendFuture<DaemonRecovery>;
    fn daemon_list_sessions(&self) -> BackendFuture<Vec<SessionHint>>;
    fn session_launch(&self, project: &str, worktree: &str, fresh: bool) -> BackendFuture<u64>;
    fn session_restart(&self, project: &str, worktree: &str, fresh: bool) -> BackendFuture<u64>;
    fn session_terminate(&self, project: &str, worktree: &str) -> BackendFuture<()>;
    fn stop_all_sessions(&self) -> BackendFuture<()>;
    fn daemon_restart(&self) -> BackendFuture<()>;
    fn daemon_shutdown(&self) -> BackendFuture<()>;
    fn reveal_daemon_log(&self) -> BackendFuture<()>;
    fn recovery_resume_now(&self) -> BackendFuture<()>;
    fn recovery_focus(&self, project: &str, worktree: &str) -> BackendFuture<()>;
    fn recovery_start_fresh(&self, project: &str, worktree: &str) -> BackendFuture<bool>;
    fn drives_list(&self, project: &str) -> BackendFuture<Vec<DriveView>>;
    /// NEW: one drive verb. Returns the pending-prompt count (non-zero only for `TakeOver`).
    fn drive(&self, project: &str, driven: &str, action: DriveAction) -> BackendFuture<u32>;
    fn drive_swaps_confirmed_here(&self) -> BackendFuture<()>;
    fn drive_swap_report(&self, project: &str, request_id: i64, report: SwapReport) -> BackendFuture<()>;
    /// NEW: transfer (`jsonl` is the confirmed transcript) or switch (`jsonl` must be `None`,
    /// else `Invalid`). Resolves `Switched` for `TransferMode::Switch`.
    fn transfer(&self, project: &str, worktree: &str, to: CliKind, mode: TransferMode,
                jsonl: Option<String>) -> BackendFuture<TransferOutcome>;
    fn cancel_transfer(&self, project: &str, worktree: &str) -> BackendFuture<()>;
    fn transfer_settled(&self, project: &str, worktree: &str) -> BackendFuture<()>;
    fn inject_handoff_summary(&self, project: &str, worktree: &str) -> BackendFuture<bool>;
    /// NEW (doc 04): the terminal pane source (concrete `PaneSource`, shared by live and Demo).
    fn pane_source(&self) -> Arc<PaneSource>;
}
// Doc 10 adds `transfer_preview(&self, project, worktree) -> BackendFuture<Option<TransferPreview>>`
// and `transfer_diagnostics(&self, project, worktree) -> BackendFuture<Option<String>>` here.
// 05 reserves the names; it does not add them.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DriveAction { TakeOver, Pause { paused: bool }, Release }   // surf:drive (06 puts it in `surfaces::drive`)

// surf:surface/tasks.rs
pub trait Tasks: Send + Sync {
    fn board_snapshot(&self) -> BackendFuture<BoardSnapshot>;
    fn active_tasks(&self) -> BackendFuture<Vec<ActiveTask>>;
    fn task_get(&self, id: i64) -> BackendFuture<Option<TaskDetail>>;
    fn task_new(&self, title: &str, description: &str, priority: Priority, tags: Vec<String>) -> BackendFuture<Task>;
    fn task_update(&self, id: i64, patch: TaskUpdatePatch) -> BackendFuture<()>;
    fn task_done(&self, id: i64, actor: &str) -> BackendFuture<DoneResult>;
    fn task_unclaim(&self, id: i64, actor: &str) -> BackendFuture<()>;
    fn task_delete(&self, id: i64) -> BackendFuture<()>;
    fn task_claim(&self, id: i64, actor: &str) -> BackendFuture<ClaimResult>;
    fn task_release(&self, id: i64) -> BackendFuture<()>;
    fn dispatch_apply(&self, worktree: &str, task_id: i64) -> BackendFuture<DispatchOutcome>;
}

// surf:surface/projects.rs
pub trait Projects: Send + Sync {
    fn list_projects(&self) -> BackendFuture<Vec<ProjectSummary>>;
    fn current_project(&self) -> BackendFuture<Option<ProjectSummary>>;
    fn projects_overview(&self) -> BackendFuture<Vec<ProjectOverview>>;
    fn worktrees(&self) -> BackendFuture<ProjectWorktrees>;
    fn reorder_projects(&self, order: &[String]) -> BackendFuture<()>;
    fn set_active_project(&self, key: &str) -> BackendFuture<()>;
    fn remove_project(&self, key: &str) -> BackendFuture<()>;
    fn reveal_project_root(&self, key: &str) -> BackendFuture<()>;
    fn open_worktree_folder(&self, project: &str, worktree: &str) -> BackendFuture<()>;
    fn open_worktree_shell(&self, project: &str, worktree: &str) -> BackendFuture<()>;
    fn onboard_project(&self, path: &str) -> BackendFuture<ProjectSummary>;
    fn detect_legacy(&self) -> BackendFuture<Option<String>>;
    fn migrate_legacy(&self) -> BackendFuture<Option<ProjectSummary>>;
    fn discover_worktrees(&self, root: &str) -> BackendFuture<Vec<WorktreeCandidate>>;
    fn set_worktrees(&self, key: &str, entries: Vec<WorktreeEntry>) -> BackendFuture<()>;
    fn create_worktree(&self, key: &str, name: &str) -> BackendFuture<String>;
}

// surf:surface/diff.rs
pub trait Diff: Send + Sync {
    fn diff_summary(&self, key: &str, worktree: &str, ignore_ws: bool) -> BackendFuture<Vec<DiffFileSummary>>;
    fn diff_committed(&self, key: &str, worktree: &str, ignore_ws: bool) -> BackendFuture<Vec<DiffFileSummary>>;
    fn file_diff(&self, key: &str, worktree: &str, query: &FileDiffQuery) -> BackendFuture<Arc<FileDiff>>;
    fn diff_revision(&self, key: &str, worktree: &str) -> BackendFuture<String>;
    fn diff_base(&self, key: &str, worktree: &str) -> BackendFuture<DiffBaseInfo>;
    fn set_diff_base(&self, key: &str, worktree: &str, base: Option<DiffBase>) -> BackendFuture<()>;
    fn diff_watch(&self, key: &str, worktree: &str) -> DiffWatch;
}

// surf:surface/settings.rs
pub trait Settings: Send + Sync {
    fn get_settings(&self) -> BackendFuture<SettingsSnapshot>;
    fn save_project_settings(&self, save: ProjectSettingsSave) -> BackendFuture<()>;
    fn save_user_settings(&self, save: UserSettingsSave) -> BackendFuture<()>;
    fn set_skip_permissions(&self, cli: CliKind, enabled: bool) -> BackendFuture<()>;
    fn commit_settings_to_project(&self) -> BackendFuture<()>;
    fn available_providers(&self) -> BackendFuture<ByCli<bool>>;
    fn health_list(&self) -> BackendFuture<Vec<HealthFinding>>;
    fn deps_status(&self) -> BackendFuture<DepsStatus>;
    fn deps_restart_to_finish(&self) -> BackendFuture<DepsStatus>;
    fn deps_recheck(&self) -> BackendFuture<DepsStatus>;
    fn deps_doctor(&self) -> BackendFuture<Vec<DoctorRow>>;
    fn deps_details(&self) -> BackendFuture<String>;
    fn deps_install(&self, tier: Option<DepsTier>, confirm_overwrite: bool) -> BackendFuture<()>;
    fn deps_snooze_upgrade(&self) -> BackendFuture<()>;
    fn deps_set_herdr_bin(&self, path: Option<String>) -> BackendFuture<DepsStatus>;
}

// surf:surface/agent_updates.rs
pub trait AgentUpdates: Send + Sync {
    fn agent_updates_status(&self) -> BackendFuture<AgentUpdatesSnapshot>;
    fn agent_updates_check(&self, force: bool) -> BackendFuture<AgentUpdatesSnapshot>;
    fn agent_update_skip(&self, cli: CliKind, version: &str) -> BackendFuture<AgentUpdatesSnapshot>;
    fn agent_update_restart(&self, cli: CliKind) -> BackendFuture<Vec<UpdateSession>>;
    fn set_agent_update_check_hours(&self, hours: u32) -> BackendFuture<()>;
    fn agent_update_run(&self, cli: CliKind) -> BackendFuture<RunPlan>;
    fn agent_update_close(&self) -> BackendFuture<()>;
    fn agent_update_live_sessions(&self, cli: CliKind) -> BackendFuture<Vec<UpdateSession>>;
    fn agent_update_stop(&self, cli: CliKind) -> BackendFuture<Vec<UpdateSession>>;
}

// surf:surface/perf.rs
pub trait Perf: Send + Sync {
    /// NEW: sampling runs while any `PerfLease` lives; the last drop stops it at once and
    /// clears the snapshot.
    fn perf_watch(&self) -> PerfLease;
    fn perf_snapshot(&self) -> BackendFuture<Option<PerfSnapshot>>;
}
#[must_use = "dropping the lease stops sampling"]
pub struct PerfLease { release: Option<Box<dyn FnOnce() + Send>> }   // same shape as DiffWatch
impl PerfLease { pub fn new(release: impl FnOnce() + Send + 'static) -> PerfLease; pub fn none() -> PerfLease; }

// surf:updates.rs: unchanged (`Updates`, `UpdatesOff`, `UPDATES_OFF`, `subscribe_updates`).
```

Calls made while writing the list:
- **`SettingsSection` stays** in `surf` (the rail's open-settings request type), but it is no longer a `ui_stub` argument.
- **`Perf` lease semantics.** Today the app holds a 10-second lease it renews every 4 seconds (`gpui/app/src/perf_lease.rs`, a queue with a `Barrier`, a renew timer and a refcount), because the lease dates from the webview. In-process, a drop guard is reliable, so: live keeps a holder count in its state, the first `perf_watch()` starts the sampler (`keitora_core::perf::Lease::renew`), the poller renews the core `Lease` on every tick while the count is above zero (the poll period `ACTIVITY_POLL` is 2.5 s, under the 10 s expiry), and the last drop calls `Lease::release` (which wakes the sampler and clears the snapshot). The Demo counts holders the same way and drops `PERF_LEASE_STEPS`. The app's `perf_lease.rs` (277 lines, with `LEASE_RENEW`, `PerfLeaseGuard`, `LeaseOp`) is deleted; `perf_overlay` holds a `surfaces::PerfLease` in the field that held `PerfLeaseGuard`. The app type `perf_lease::PerfLease` and the surfaces type share a name only until that commit.
- **`drive` returns `u32`.** The rail already maps pause/release to `0` (`.map_ok(|()| 0)` in `rail.rs`), so the merged call keeps `take_over`'s pending-prompt count and returns `0` for the others. The contract tests `take_over_of_an_undriven_worktree_is_zero` and `release_or_pause_of_an_undriven_worktree_fails_with_the_store_text` carry over unchanged.
- **`transfer` and `Switched`.** `TransferMode { Transfer, Switch }` is the model's existing enum (06 moves it to `surfaces::transfer`). `jsonl` with `Switch` is `Invalid("a switch carries no transcript")`; this is a new rule, written once in `surf:rules` (`switch_with_transcript_refusal`) and called by both sides.
- **`ui_stub` is removed, not turned into a Demo knob** (deviates from R11's wording; R11 is not wrong in intent). A Demo-only knob is not reachable through the `Keitora` handle, so the three call sites (`rail.rs`: `UiStub::OpenSettings` and `UiStub::Deps`; `shell/close.rs` `quit_for_update`: `UiStub::QuitForUpdate`) would have nothing to call. The real backend already ignores the call (`UiStub` docs: "a real backend has nothing to do for it"). The commit deletes the three calls, `UiStub`, `ActionKind::UiStub`, `Action::Stub`, and the Demo test `ui_stubs_are_recorded_and_change_nothing`. The tests that asserted `Action::Stub(...)` assert the effect instead (`banners_tests.rs`, `focus/tests/shell.rs`: the quit latch set; `rail_tests.rs`: the settings drawer opened on the section / the deps dialog open). `SettingsSection` stays.
- **`home_dir`** (the `Home` read kind in `store.rs`) becomes a store constructor argument `user_home: Option<String>` taken from `RunSettings` (`homes.user.home`; `None` in a Demo run, where the Demo scenario's own home text is not needed because the rail only shows it under a real path). Test: `the_store_reads_the_user_home_from_the_run_settings`.
- **`SWAP_NOT_WAITING`** loses its `brand::pick` (D7): a plain `&str` ("the swap is no longer waiting for Keitora"), moved to `surf:rules`.

### The `Keitora` handle (`surf:keitora.rs`)

```rust
#[derive(Clone)]
pub struct Keitora {
    pub sessions: Arc<dyn Sessions>,
    pub tasks: Arc<dyn Tasks>,
    pub projects: Arc<dyn Projects>,
    pub diff: Arc<dyn Diff>,
    pub settings: Arc<dyn Settings>,
    pub agent_updates: Arc<dyn AgentUpdates>,
    pub updates: Arc<dyn Updates>,
    pub perf: Arc<dyn Perf>,
    events: Arc<dyn Events>,
}
pub trait Events: Send + Sync { fn subscribe(&self) -> EventReceiver; }
pub struct Surfaces { pub sessions: Arc<dyn Sessions>, /* the other seven, same names */ }
impl Keitora {
    pub fn new(surfaces: Surfaces, events: Arc<dyn Events>) -> Keitora;
    /// One stream of every `Event`, every Surface's. Every subscriber sees every event
    /// emitted after it subscribed.
    pub fn subscribe(&self) -> EventReceiver;
}
```

Fields are public so a view that needs only the board takes `&dyn Tasks` (`keitora.tasks.as_ref()`), and a test builds a handle with one real Surface and stubs for the rest. `Updates` keeps its own `subscribe_updates` stream (a separate event type).

**How each world constructs it**
- **Live:** `Live::open(settings: &RunSettings, host: SessionsHost, opener: Arc<dyn Opener>) -> Live` (the old `RealBackend::new`/`with_sessions`/`with_tuned_sessions` collapse into this one, taking the shapes W1/W2/W4 left: `Home::new(&RunSettings)`, the `LiveHost`), then `live.keitora(updates: Arc<dyn Updates>) -> Keitora` builds the eight Surfaces. The app's updater (`keitora-updater`) is passed in; `UpdatesOff` when there is none.
- **Demo:** `Demo::new(scenario: Scenario, timer: Arc<dyn Timer>) -> Demo` (today `MockBackend::new`; `named` stays), then `demo.keitora() -> Keitora`; the Demo's own `Updates` impl is one of the eight Surfaces, so `keitora()` takes no argument. `Demo` is `Clone` (one `Arc` inside), as `MockBackend` is today.

### `keitora-live`: one executor, one struct per Surface

`live:exec.rs`:

```rust
/// The plumbing every Surface shares. Everything `RealBackend` owned except the pieces
/// one Surface alone uses.
pub(crate) struct Exec {
    state: Arc<State>,
    worker: Worker,
    poller: Arc<Poller>,
    _stop_poll: mpsc::Sender<()>,                       // dropping the last Arc ends the session poll
    sessions: Option<(Arc<sessions::Sessions>, Worker)>,// the server host and its worker; None = every session action refused
    hooks: Option<HookWriter>,
    _status: Option<Arc<StatusLink>>,
    #[cfg(test)] poll_thread: Mutex<Option<std::thread::JoinHandle<()>>>,
}
impl Exec {
    pub(crate) fn job<T: Send + 'static>(&self, f: impl FnOnce(&State) -> Result<T, BackendError> + Send + 'static) -> BackendFuture<T>;
    pub(crate) fn write<T: Send + 'static>(&self, f: impl FnOnce(&State) -> Result<T, BackendError> + Send + 'static) -> BackendFuture<T>; // job, then poller.run_once
    pub(crate) fn session_job<T: Send + 'static>(&self, f: impl FnOnce(&Arc<sessions::Sessions>, &Arc<State>) -> Result<T, BackendError> + Send + 'static) -> BackendFuture<T>;
    pub(crate) fn events(&self) -> Arc<dyn Events>;     // today `lock(&state.subscribers)` in `RealBackend::subscribe`
}
```

The three hops are today's `RealBackend::job`, `write` and `session_job` (`real.rs`), moved verbatim and made `pub(crate)`. The seven structs each hold `Arc<Exec>` plus what only they need:

| Struct | Implements | Extra fields | Today's source |
|---|---|---|---|
| `LiveSessions` | `Sessions` | `Arc<PaneSource>` (04) | `real.rs` session/drive/transfer/daemon/recovery forwarders; `sessions/*`, `flows/{drive*,transfer}`, `server`, `poll`, `status`, `hooks` stay where they are |
| `LiveTasks` | `Tasks` | | `real.rs` task forwarders; `tasks.rs` |
| `LiveProjects` | `Projects` | | `registry_view.rs`, `setup.rs`, `opener.rs`, `first_run`; `Arc<dyn Opener>` |
| `LiveDiff` | `Diff` | `engine`, `pool`, `scans`, `watching` (moved out of `RealBackend`) | `diff.rs` |
| `LiveSettings` | `Settings` | `Arc<settings::Settings>` (the module's struct; shared with `LiveAgentUpdates`) | `drawer.rs`, `settings.rs`, `health.rs`, `managed_cli.rs` |
| `LiveAgentUpdates` | `AgentUpdates` | `Arc<settings::Settings>`, a `Sessions` handle for stop/restart | `settings.rs` (agent updates), `flows/agent_update` |
| `LivePerf` | `Perf` | `Arc<PerfHolders>` (count + core `Lease`) | `State.perf` |

The struct named `Sessions` in `live:sessions/mod.rs` and `Settings` in `live:settings.rs` keep their names (they are the engines); the Surface structs use the `Live` prefix, and the traits are imported as `keitora_surfaces::{Sessions as SessionsSurface, ...}` only where both appear in one file. `RealBackend`'s forwarding table (`impl Backend for RealBackend`, about 800 lines) is deleted; each forwarder moves to its Surface struct (mostly one line: `self.exec.job(...)`). `Live` is `pub struct Live { exec: Arc<Exec>, diff: Arc<LiveDiff>, settings: Arc<settings::Settings> }` plus the test helpers `RealBackend` had (`poll_sessions_once`, `settle`, `session_map`), which become methods on `Live`.

### `keitora-demo`: one state, one struct per Surface

The Demo keeps `State` (`demo:state.rs`, split out of `mock.rs`) and `Demo` (`demo:lib.rs`). The `impl Backend for MockBackend` block is split by Surface into `demo:surface/{sessions,tasks,projects,diff,settings,agent_updates,updates,perf}.rs`; each is a newtype over `Demo` (`DemoSessions(Demo)`, ...). `Demo::keitora()` clones `self` into each. Demo-only API stays on `Demo` (not in any trait): `tick`, `ticker`, `scripts`, `step_scripts`, `set_*`, `fail_next`, `refuse_next`, `delay`, `clear_delay`, `hold_*`/`release_*`/`fail_next_*` reads, `action_log`, `perf_sample_now`, `CLAIM_TICKS`, `DEFAULT_BUSY_TICKS`, `TICK_MS`, `WAKE_EVERY`, the `*_STEPS` consts (except `PERF_LEASE_STEPS`, deleted), `TransferScript`, `typed_prompts`, `ask_drive_swap`, `add_drive`. Deleted with their trait methods: `set_tasks_read_only`, `Action::Stub`, `ActionKind::UiStub`, `PERF_LEASE_STEPS`, the `lease_until` field, `HERDR_FLOOR` (06: core's is used). `Action` and `ActionKind` stay, with the merged calls: `Action::Drive`, `Action::Transfer { mode, .. }` replace the five old variants (the log keeps one entry per call).

`demo` gains a dependency on `keitora-tasks` (for `rules`) and `keitora-core` (for `deps::floor::HERDR_FLOOR`); it already links `keitora-surfaces`.

### Shared rules (R12): the 18 copies

`keitora_tasks::rules` (new, `crates/keitora-tasks/src/rules.rs`; 06 creates the file with `validate_worktree_name`) holds pure functions over plain values that return the message, never a `BackendError`; the SQL store maps `Some(m)` to `BackendError::Conflict(m)` (today's behaviour), `keitora-live` maps `Conflict` to `Invalid` (`gpui/backend/src/tasks.rs`), and the Demo returns `Invalid(m)` directly. The seam therefore pins the kind: every refusal below reaches the app as `BackendError::Invalid`, asserted by the contract suite. `keitora_surfaces::rules` (new, `surf:rules.rs`) holds the seam-level ones.

| # | Rule | Copy today (`gpui/backend-mock/src/mock.rs`) | Original | New home and signature |
|---|---|---|---|---|
| 1 | claim: owned elsewhere, blocked, done/cancelled | `State::claim` | `sqlite_backend.rs` `claim` | `keitora_tasks::rules::claim_refusal(id: i64, status: &str, assigned_to: Option<&str>, blocked_by: &[i64], actor: &str) -> Option<String>` |
| 2 | blocked list | `State::blocked_refusal` | `sqlite_backend.rs` (3 sites) | `rules::blocked_refusal(id: i64, blocked_by: &[i64]) -> Option<String>` ("task #{id} is blocked by: #a, #b") |
| 3 | reserve / dispatch assign: owned elsewhere, blocked, not open | `State::assign_refusal` | `sqlite_backend.rs` `reserve` | `rules::reserve_refusal(id, status, assigned_to, blocked_by, worktree: &str) -> Option<String>` |
| 4 | release | `State::release` | `sqlite_backend.rs` `release` | `rules::release_refusal(id: i64, status: &str) -> Option<String>` |
| 5 | done: not assigned to the actor | `State::done` | `sqlite_backend.rs` `done` | `rules::done_refusal(id: i64, assigned_to: Option<&str>, actor: &str) -> Option<String>` |
| 6 | unclaim: not assigned to the actor | `State::unclaim` | `sqlite_backend.rs` `unclaim` | `rules::unclaim_refusal(id: i64, assigned_to: Option<&str>, actor: &str) -> Option<String>` |
| 7 | update with an empty patch | `State::update` | `sqlite_backend.rs` `update` | `rules::NOTHING_TO_UPDATE: &str = "nothing to update"` and `rules::update_refusal(patch_is_empty: bool) -> Option<String>` |
| 8 | delete a depended-on task | `State::delete` | `keitora-tasks/src/backend.rs` `dependents_conflict` (`pub(crate)`) | `rules::delete_refusal(id: i64, dependents: &[i64]) -> Option<String>`; `dependents_conflict` becomes a one-line wrapper |
| 9 | dispatch queued reason | inline in `State::dispatch` | `keitora_tasks::dispatch::queued_reason` | **moved** to `rules::queued_reason(worktree: &str, terminated: bool) -> String`; `dispatch.rs` re-exports it so `keitora-core/src/drive/request.rs`, `gpui/backend/src/tasks.rs` and `src-tauri` (until deleted) keep compiling |
| 10 | dispatch to an unknown worktree | inline (`NotFound`) | `keitora_tasks::dispatch::unknown_worktree_refusal` | **moved** to `rules::unknown_worktree_refusal(worktree, configured: &[String]) -> Option<String>`, same re-export. The Demo's `NotFound` becomes `Invalid(m)` with the store's words (it differed). |
| 11 | new worktree name | `State::create` (the model's `validate_worktree_name`) | `keitora-tasks/src/discovery.rs` | `rules::validate_worktree_name(name: &str, existing: &[String]) -> Result<(), String>` (created by 06) |
| 12 | dispatch gate | inline `idle` in `State::dispatch` | `gpui/backend/src/tasks.rs` `dispatch_gate` (W2-4 leaves one fn) | `keitora_surfaces::rules::dispatch_gate(row: Option<&WorktreeSession>, live: bool, agent: bool, settling: bool) -> Gate`, with `pub enum Gate { Go, Offline, Stale, Starting, NotIdle(String), SendSettling, NoAgent }` moved with it. The Demo calls it with `live = connected && available && !terminated`, `agent = true`, `settling = false`. |
| 13 | already dispatched | `ALREADY_DISPATCHED` use | `gpui/model/src/tasks.rs` (06: to `surfaces::tasks`) | stays `keitora_surfaces::tasks::ALREADY_DISPATCHED`; both call it |
| 14 | transfer already in progress | `State::transfer` | `gpui/backend/src/flows/transfer.rs` `IN_PROGRESS` and the second copy `gpui/backend-api/src/contract_flows.rs` `IN_PROGRESS` | `keitora_surfaces::rules::TRANSFER_IN_PROGRESS: &str`; the two other consts are deleted |
| 15 | reorder is not a permutation | `State::reorder` | `gpui/backend/src/real.rs` (inline) | `keitora_surfaces::rules::reorder_refusal(order: &[String], have: &[String]) -> Option<String>`; live and Demo both call it |
| 16 | restart of a terminated lane | `State::launch` | `gpui/backend/src/sessions/mod.rs` (inline) | `keitora_surfaces::rules::restart_terminated_refusal(resolved: &str, worktree: &str) -> String` |
| 17 | blank herdr path | `State::deps_set_herdr_bin` | `gpui/backend/src/settings.rs` / core deps | `keitora_surfaces::rules::herdr_path_refusal(path: Option<&str>) -> Option<String>` ("no herdr path given" for a blank path) |
| 18 | "No update is available." | `Demo` `Updates::update_download` | `gpui/updater/src/release.rs` (a second literal in `src-tauri/src/updater/mod.rs`, deleted with Tauri) | `keitora_surfaces::updates::NO_UPDATE_AVAILABLE: &str`; the updater, the Demo and `updates_contract` use it. (The proposal's "moves from src-tauri to the updater" is already true for `gpui/updater`; what remains is the literal copies.) |

Also moved from `surf:backend.rs`: `SWAP_NOT_WAITING` (to `surf:rules`, no `brand::pick`). Wording the Demo keeps as its own scripted behaviour, not a copy of a real rule (`agent_claim`'s "not reserved to a worktree", the `available` check on launch, the update-phase messages, the deps install/restart refusals): the contract suite asserts the core-owned deps wording against both worlds (`the_manual_tier_is_refused`, `restart_to_finish_with_nothing_waiting_is_refused` already exist).

**Divergence found.** The Demo's drive-conflict message (`"@{driven} is already driven"`) is shorter than the store's (`keitora-tasks/src/drive_store.rs`: `"@{driven} is already driven by @{owner} (use --force to take over)"`). The contract suite never asserted it, so nothing caught it. The Demo now builds the message through `keitora_tasks::drive_store`'s wording (extract the format into `keitora_tasks::rules::already_driven_refusal(driven: &str, owner: &str) -> String`, called by `drive_store.rs` and the Demo; a 19th shared rule found while checking the 18).

### Contract suite

`Subject` is one struct for every Surface (`surf:contract/mod.rs`, behind the `contract` feature, as `World`):

```rust
pub struct Subject {
    pub keitora: Keitora,
    pub keep: Box<dyn Any>,                          // temp dirs and the like
    pub set_hook: SetHook,                           // from today's `Subject`
    pub set_task_title: SetTaskTitle,
    pub tick: Box<dyn Fn()>,
    pub crash_server: Option<Box<dyn Fn(bool)>>,
    pub step_recovery: Box<dyn Fn()>,
    pub codex: FakeCodexScript,                      // from `FlowsSubject`
    pub panes: FakePanes,
    pub finish_run: Box<dyn Fn(CliKind, i32)>,
    pub run_until: Box<dyn Fn(Until)>,               // today's `FlowsSubject::tick` (renamed: `tick` is taken)
    pub seed_drive: SeedDrive,
    pub saved: Box<dyn Fn() -> Saved>,               // from `SettingsSubject`
    pub herdr_fixture: Box<dyn Fn() -> String>,
    pub publish_newer: Box<dyn Fn() -> String>,      // from `UpdatesSubject`
}
pub type Make<'a> = &'a dyn Fn(&World) -> Subject;
```

The proposal said all four macros share `make: fn(&World) -> Subject`; they do not. Only `backend_contract!` takes `&World`; `flows_contract!`, `settings_contract!` and `updates_contract!` take `fn() -> FlowsSubject` / `SettingsSubject` / `UpdatesSubject` and the mock builds `World::standard()` itself (`gpui/backend-mock/src/lib.rs`, the `mock_flows_contract` module). After the merge every maker takes `&World`; the settings, flows and updates macros pass `&World::standard()`. `UpdatesSubject`, `FlowsSubject`, `SettingsSubject`, `MakeSettings`, `MakeUpdates` and the `FlowsSubject::tick` wrapper are deleted. Every world fills every field (the live and Demo makers already fill all of them separately today, so their union is satisfiable).

**Macros** (`#[macro_export]`, each expands `mod <name>` with one `#[test]` per contract fn in `surf:contract/<surface>.rs`; the launch-gating attribute `$(, launches: #[$launch:meta])?` stays on the macros that have it today):

| Macro | Tests today | Added | Total |
|---|---|---|---|
| `sessions_contract!` | 22 from `backend_contract!` + 16 from `flows_contract!` | | 38 |
| `tasks_contract!` | 15 | | 15 |
| `projects_contract!` | 14 (incl. `every_read_resolves`, which reads every Surface through the handle) | | 14 |
| `diff_contract!` | 5 | | 5 |
| `settings_contract!` | 2 from `backend_contract!` + 9 from `settings_contract!` | | 11 |
| `agent_updates_contract!` | 5 from `flows_contract!` + 3 from `settings_contract!` | | 8 |
| `updates_contract!` | 4 | | 4 |
| `perf_contract!` | 0 | 4 | 4 |

95 tests become 99. Test names are unchanged except where a method merged (`take_over_*`, `pause_then_resume_flips_the_flag`, `release_*` keep their names and call `keitora.sessions.drive(..)`; the transfer tests call `transfer(.., TransferMode::Transfer, ..)`; `a_switch_ends_switched` uses `TransferMode::Switch`). The mapping by name:
- **Sessions:** `sessions_follow_the_world`, `stale_iff_no_server`, `daemon_status_is_well_formed`, `launch_terminate_restart_follow_the_mock`, `stop_all_takes_every_session_offline`, `a_restart_resumes_the_launch_conversation`, `fresh_starts_a_new_conversation_and_the_next_restart_resumes_it`, `a_terminated_session_is_not_resumed_by_recovery`, `a_server_crash_is_recovered_and_its_sessions_resumed`, `resume_now_ends_a_memory_wait`, `recovery_focus_resumes_a_queued_session_first`, `recovery_start_fresh_resumes_it_fresh`, `daemon_shutdown_stops_only_its_own_server`, `a_hook_change_tells_sessions_changed`, `a_background_hook_change_reaches_the_overview`, `a_launched_background_lane_shows_its_agent_s_hook_state`, `a_relaunch_forgets_the_last_agent_s_prompt`, `the_overview_and_sessions_list_agree_on_the_active_project`, `activity_follows_the_world`, `working_iff_build_without_a_server`, `recovery_is_quiet_without_a_server`, `a_swap_report_nothing_waits_for_is_unavailable`, then the transfer, inject and drive tests of `flows_contract!`. (Cross-Surface tests use two fields of the one handle, for example `keitora.projects.projects_overview()` in `a_background_hook_change_reaches_the_overview`.)
- **Tasks:** the 15 `board_*`, `active_tasks_*`, `task_*`, `new_task_*`, `update_*`, `claim_*`, `unclaim_*`, `release_*`, `delete_*`, `dispatch_*`, `no_active_project_has_an_empty_board`, `an_outside_task_write_tells_tasks_changed`, `every_task_write_resolves`.
- **Projects:** `lists_projects_in_order`, `current_project_is_the_active_entry`, `worktrees_follow_the_world`, `overview_follows_the_world`, `set_active_*`, `reorder_*`, `remove_*`, `no_active_project`, `every_project_setup_action_resolves`, `every_read_resolves`.
- **Diff:** the 5 `diff_*`/`set_diff_base_*`/`a_watched_revision_holds_still`/`a_broken_base_*`.
- **Settings:** `settings_follow_the_world`, `every_settings_write_resolves`, `the_project_form_saves_and_reads_back`, `the_user_form_and_skip_permissions_read_back`, `the_deps_reads_answer`, `claude_is_always_available`, `a_pin_is_saved_and_cleared`, `a_blank_pin_is_refused`, `an_install_runs_to_done_and_tells`, `the_manual_tier_is_refused`, `restart_to_finish_with_nothing_waiting_is_refused`.
- **AgentUpdates:** `agent_updates_cover_every_provider`, `a_skip_is_saved`, `check_hours_are_saved_as_given`, `a_run_needs_a_command`, `a_run_reports_running_then_its_outcome`, `a_run_types_the_vetted_command`, `close_ends_the_run_and_is_idempotent`, `stop_emits_first_and_restart_hands_back_the_stopped`.
- **Updates:** `the_seed_is_idle`, `a_check_finds_a_newer_release`, `refusals_use_the_updater_s_words`, `a_download_then_apply`.
- **Perf (new):** `a_perf_watch_starts_sampling_and_tells`, `a_second_watch_keeps_sampling_until_both_drop`, `dropping_the_last_watch_stops_sampling_and_clears_the_snapshot`, `no_snapshot_exists_before_a_watch`.

The contract also pins error kinds: new tests in `tasks_contract!` `a_refused_claim_is_invalid_not_a_conflict`, `a_refused_release_is_invalid`, `a_refused_done_is_invalid` (assert `BackendError::Invalid` and the store's exact words from `rules`), and `projects_contract!` `reorder_refuses_a_non_permutation` also asserts the words from `rules::reorder_refusal` (102 tests in all; the three kind tests are the "pinned along the way").

**Where each world runs them:** `demo:lib.rs` (cfg(test)): `sessions_contract!(demo_subject)` and the other seven; `live:` (cfg(test), `contract_tests.rs`, over a Test home from doc 03): the same eight macros (these are the real-path suites; Windows-only where they launch panes, via `launches: #[cfg(windows)]` on `sessions_contract!` and `agent_updates_contract!`).

### App migration: ~31 files off `Arc<dyn Backend>`

Strangler order, so every commit builds and every view is edited once. First an adapter, then the app file by file, then the worlds, then the old trait goes.

1. **Adapter.** `surf:legacy.rs`: `Keitora::over(backend: Arc<dyn Backend>, updates: Arc<dyn Updates>) -> Keitora`, implemented by one struct `LegacySurfaces(Arc<dyn Backend>)` that implements the seven traits by forwarding to the old trait (it exists only between commits 7 and 17 below).
2. **Views take what they use.** A view or controller takes `Arc<dyn Tasks>` (not `Keitora`) when it needs one Surface; `Keitora` when it needs two or more or the events. Per-file table (Surfaces each file calls, counted from `git grep`; the three W8 files change only their controller's `run`, per doc 07):

| Batch | Files | Surfaces used |
|---|---|---|
| B1 core | `main.rs`, `store.rs`, `updates.rs` | store: Sessions, Projects, Updates, events; `main.rs` builds the `Keitora` and hands it down |
| B2 rail | `rail.rs`, `rail_tests.rs`, `shell/close.rs`, `settings/daemon.rs`, `deps_ctl.rs` | Sessions (8), Projects (7), Settings (6 via deps) |
| B3 board | `board/mod.rs`, `board/inspector.rs`, `board/tests.rs`, `dialog/task_form.rs` | Tasks (4/5/2), Projects (1) |
| B4 banners | `banners.rs`, `banners_tests.rs`, `pane_overlay_store.rs`, `pane_overlay_store_tests.rs`, `dialog/agent_update.rs`, `settings/agents.rs`, `perf_overlay.rs`, `perf_overlay_tests.rs` | Sessions (9), AgentUpdates (4), Perf (the guard) |
| B5 data | `dialog/add_project.rs`, `dialog/create_worktree.rs`, `dialog/worktree_picker.rs`, `dialog/tests.rs`, `settings/form.rs`, `settings/mod.rs`, `diff/mod.rs`, `diff/tests.rs` | Projects (3/1/2), Settings (5), Diff (7/2) |
| B6 focus | `focus/mod.rs`, `focus/tests.rs`, `focus/session_smoke.rs`, `focus/tests/shell.rs` | Sessions (2/1/7), Projects (3) |

`perf_lease.rs` is gone before B4 (the perf commit). Test helpers that build a `MockBackend` (`app_menu.rs`, `demo.rs`, `screenshot.rs` and the tests above) call `Demo::keitora()` in the same batch as the file they sit in. The out-of-scope list from doc 07 (`pane_overlay_store`, `UpdatesStore`, `DepsController`, `diff/mod.rs`, `settings/*`, `dialog/*`, `board/inspector.rs`, `perf_overlay`, `shell/close.rs`, `focus/session_smoke.rs`) is in B1-B6: W6 edits them, contrary to this doc's earlier sentence "the view call sites are edited once" (true only for the three W8 views).

## Interfaces with other docs

- Needs [06-model-split.md](06-model-split.md) (W7) and [07-view-intents.md](07-view-intents.md) (W8) first (W7 -> W8 -> W6). From 06: `TransferMode`, `DriveSwapAsk`, `SwapReport`, `perf::*` wire types and `keitora_tasks::rules` (the file and `validate_worktree_name`) exist; `DriveAction`, `PerfLease` and `Gate` are added here. From 07: the controllers' `run` are the only rail/board/banner call sites.
- Needs [04-server-and-sessions.md](04-server-and-sessions.md): `PaneSource`, `BindingFeed`, `PaneBinding` in `keitora-surfaces`; `LiveHost`; server control in Sessions. **Conflict:** 04 says `keitora-surfaces` "depends on neither `keitora-live` nor `keitora-terminal`", but `impl TerminalSource for PaneSource` (the trait is `gpui/terminal/src/source/mod.rs`) and `Arc<dyn StreamPort>` (`keitora-stream`, `gpui/stream/src/port.rs`) force `keitora-surfaces` to depend on `keitora-terminal` and `keitora-stream`. The reverse edge is impossible (06 keeps terminal free of surfaces and model). This doc takes the dependency: `keitora-surfaces` -> `keitora-terminal`, `keitora-stream`. 04 must say so. `Timer` is already in `surf:timer.rs`, so 04's contingent "move `Timer`" does not happen.
- Provides to [03-test-home.md](03-test-home.md): `World` and the `contract` feature (macros and `Subject`) in `keitora-surfaces`; test-home's `use` lines are the only edit.
- Provides to [08-harness.md](08-harness.md): `Demo::new(scenario, timer)`, `Demo::keitora()`, `Scenario`/`SCENARIOS`, the Demo-only knobs above.
- Provides to [10-parity-and-cleanup.md](10-parity-and-cleanup.md): the Sessions Surface with reserved names `transfer_preview` and `transfer_diagnostics` (10 adds them); `NO_UPDATE_AVAILABLE`.
- Needs [02-sandbox-and-guard-removal.md](02-sandbox-and-guard-removal.md): W2-4 leaves one `dispatch_gate(row, live, agent, settling)` and deletes `tasks_writable`, `Action::Stub` is not W2's; this doc deletes it. `Gate::NoAgent` is in the enum 02 keeps.
- Needs [01-run-settings.md](01-run-settings.md): `RunSettings.homes.user.home` replaces `home_dir`; `RunSettings::demo()` has no homes.
- [11-docs.md](11-docs.md): glossary entries "Surface" and "Keitora handle"; `docs/architecture.md` crate list.

## Commit plan

Each commit builds, runs the touched crates' tests (`cargo test -p <crate>` for tasks, surfaces, demo, live, app, updater), and keeps moves separate from edits. Messages carry no task IDs.

1. `refactor(tasks): share the store's refusals through a rules module` (rules 1-11 in `keitora_tasks::rules`; `sqlite_backend.rs`, `backend.rs` `dependents_conflict` and `dispatch.rs` re-exports call them; `already_driven_refusal`). Tests: `rules.rs` `a_claim_by_another_actor_names_the_owner`, `a_blocked_task_lists_its_blockers`, `a_reserve_refuses_a_task_that_is_not_open`, `a_release_refuses_done_cancelled_and_backlog`, `a_done_by_a_non_owner_names_the_owner`, `an_unclaim_by_a_non_owner_is_refused`, `an_empty_patch_is_refused`, `a_depended_on_task_lists_its_dependents`, `a_busy_and_a_terminated_lane_read_differently`, `an_unknown_worktree_lists_the_configured_ones`, `a_drive_conflict_names_the_current_driver`; plus the existing store tests keep passing (the words are unchanged).
2. `refactor(surfaces): share the seam's refusals through a rules module` (rules 12, 14-17 and `SWAP_NOT_WAITING`, `NO_UPDATE_AVAILABLE`, `switch_with_transcript_refusal`; live and `contract_flows.rs` switch to them; the second `IN_PROGRESS` and the `brand::pick` on the swap const go). Tests in `surf:rules.rs`: `a_stale_row_is_not_a_go`, `a_bare_shell_lane_is_no_agent`, `a_settling_lane_is_not_ready`, `a_reorder_must_list_every_project_once`, `a_terminated_lane_is_launched_not_restarted`, `a_blank_herdr_path_is_refused`, `a_switch_with_a_transcript_is_refused`.
3. `refactor(demo): call the shared rules instead of copies` (delete the 18 copies in `mock.rs`; Demo returns `Invalid` for the unknown-worktree and drive-conflict refusals, with the store's words). Tests: update `mock_tests.rs` expectations that carried the shorter drive message; add `a_drive_conflict_reads_as_the_store_words`.
4. `refactor(perf): hold the sampler with one lease` (`Perf` semantics above on the old `Backend`: `perf_watch` replaces `perf_subscribe`/`perf_unsubscribe`; `PerfLease` guard; live holder count and poller renewal; Demo holder count; delete `app/src/perf_lease.rs`, `LEASE_RENEW`, `PERF_LEASE_STEPS`; the overlay holds the guard). Tests: `a_perf_watch_starts_sampling_and_tells`, `dropping_the_last_watch_stops_sampling_and_clears_the_snapshot`, `a_second_watch_keeps_sampling_until_both_drop` (live, over the poller, in `real_tests.rs`; Demo, in `mock_tests.rs`), and the overlay test `the_overlay_holds_a_lease_while_it_is_open`.
5. `refactor(backend): one drive call and one transfer call` (`drive`, `transfer`; the five old methods and `Action` variants go; rail and `pane_overlay_store` call them). Tests: the existing drive and transfer contract tests, renamed call sites; new `a_switch_with_a_transcript_is_invalid` in both worlds.
6. `refactor(backend): drop what the seam does not carry` (`home_dir` -> `RunSettings` in `store.rs`; `ui_stub`, `UiStub`, `tasks_revision`, `load_board`, `Action::Stub`, `ActionKind::UiStub`; asserted effects replace `Action::Stub`). Tests: `the_store_reads_the_user_home_from_the_run_settings`, `quitting_for_an_update_sets_the_quit_latch` (`shell/close.rs`), `opening_a_settings_section_opens_the_drawer_on_it` (`rail_tests.rs`).
7. `refactor(surfaces): add the Surface traits, the Keitora handle and a legacy adapter` (`surf:surface/*`, `surf:keitora.rs`, `surf:legacy.rs`; nothing uses them yet). Tests: `a_cloned_handle_shares_one_event_stream`, `the_adapter_forwards_each_call_to_the_backend` (one case per Surface, over the Demo).
8. `refactor(app): hand the store, main and updates a Keitora handle` (B1).
9. `refactor(app): hand the rail a Keitora handle` (B2).
10. `refactor(app): hand the board a Keitora handle` (B3).
11. `refactor(app): hand the banners and overlays their Surfaces` (B4).
12. `refactor(app): hand the dialogs, settings and diff their Surfaces` (B5).
13. `refactor(app): hand the focus shell its Surfaces` (B6). After it nothing under `gpui/app/src` names `dyn Backend`: `git grep "dyn Backend" -- crates/keitora-app` is empty.
14. `refactor(demo): split the mock into per-Surface structs` (`Demo`, `state.rs`, `surface/*`; `MockBackend` renamed `Demo`; `Demo::keitora()`).
15. `refactor(live): split the backend into per-Surface structs over one executor` (`Exec`, `Live*`, `Live::open`, `Live::keitora`; delete the forwarding table and the six `RealBackend` constructors' remnants).
16. `refactor(surfaces): split the contract suite by Surface` (`Subject` merge, eight macros, the three kind tests, the four perf tests; both worlds run all eight).
17. `refactor(surfaces): remove the Backend trait and the legacy adapter` (delete `Backend`, `legacy.rs`; `backend.rs` becomes `error.rs` + `event.rs`; `backend-api` doc comments updated). `git grep "trait Backend\b"` is empty.

Commits 8-13 each include the tests of the files they touch, switched from `MockBackend::new(..)`/`Arc<dyn Backend>` to `Demo::new(..).keitora()` where the Demo is already the Demo at that point; before commit 14 they use `Keitora::over(Arc::new(mock), updates)`.

## Validation

- Every commit: `cargo test` and `cargo clippy --all-targets -D warnings` for the touched crates (see commit plan), run under the machine-safety rules below. The commit that edits the most files (15, `live`) also runs `cargo test -p keitora-live` in full.
- Before staging, these must all pass:
  - `cargo test --workspace`
  - `cargo clippy --workspace --all-targets -D warnings`
  - the main-identity CI configuration
  - the slim `yarn test`
- The 99 + 3 contract tests pass on the Demo and, over a Test home, on live. The Demo's `mock_tests.rs`/`mock_settings_tests.rs` behaviour tests that duplicated a rule (claim, release, done, dispatch refusals) are deleted in commit 3 once `keitora_tasks::rules` tests cover the words; the Demo keeps only its scripting tests (ticks, `fail_next`, delay, scenario loading).
- `git grep "dyn Backend\|RealBackend\|MockBackend"` is empty at the end (except in plan docs).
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

12. **W6**: Surfaces + Demo world + shared rules + contract split.

Sequencing turns these into stage files and may re-cut boundaries. The constraints that must hold:
- W1 before W2.
- W5 before W4.
- W7 -> W8 -> W6.
- R16 before src-tauri is deleted.

Within this doc: commits 1-3 (rules) have no dependency on 4-7 and may land first; 4-6 change the old trait and must precede 7; 8-13 follow 7; 14-16 follow 13 and can be reordered among themselves; 17 is last.

## Singletonize notes

| Call | Source checked | Choice |
|---|---|---|
| Surface traits listed with signatures | `gpui/backend-api/src/backend.rs` (`Backend`, 93 methods), `updates.rs` | Listed above; counts per Surface verified (27/16/15/11/9/7/3 + 4 removed + `subscribe`). |
| Merged shapes | R11 text, `rail.rs` drive callers, `perf_lease.rs`, `transfer_worktree`/`switch_worktree_cli` signatures | `DriveAction { TakeOver, Pause { paused }, Release }` returning `u32` (as the rail already maps it); `transfer(.., TransferMode, Option<String>)`; `perf_watch() -> PerfLease` as a drop guard shaped like `DiffWatch`. |
| `ui_stub` | `rail.rs` (2 calls), `shell/close.rs`, `UiStub` docs, `mock.rs` `Action::Stub` | **Deleted, not a Demo-only knob.** A knob outside the traits is unreachable through the handle. Deviation from R11's wording, not a factual error in R11. Tests assert effects instead. |
| `home_dir` | `store.rs` `Home => home_dir`, `real.rs` `dirs::home_dir()` | Run setting: store takes `user_home: Option<String>` from `RunSettings.homes.user.home`. |
| Perf lease semantics | `keitora_core::perf::Lease` (`renew`/`release`), `ACTIVITY_POLL` 2.5 s, app renew 4 s | Holder count; poller renews the core lease while held; last drop releases at once. 10 s expiry stays as the core crash safety net. |
| `Keitora` shape | R10 | Public fields of `Arc<dyn Surface>`, a private `events: Arc<dyn Events>`, `Keitora::new(Surfaces, events)`, `subscribe()`. `Updates` keeps its own stream. |
| Live construction | `real.rs` struct (fields), `RealBackend::{new, with_sessions, with_tuned_sessions}` | One `Live::open(&RunSettings, host, opener)` and `Live::keitora(updates)`; `Exec` owns the hooks and status link so the last Surface dropped releases everything. |
| Surface struct names in live | `live:sessions/mod.rs` `Sessions`, `live:settings.rs` `Settings` exist | `Live*` prefix on the Surface structs; the engines keep their names. |
| Demo shape | `mock.rs` (one `State`, `impl Backend for MockBackend`) | One state, newtype Surface structs over a cloneable `Demo`; `impl` block split by file; no state split. |
| The 18 copied rules | `mock.rs` rule sites; originals in `sqlite_backend.rs`, `dispatch.rs`, `backend.rs`, `real.rs`, `sessions/mod.rs`, `flows/transfer.rs`, `contract_flows.rs` | Table above, with exact fn names and signatures. The refine notes that held the original list of 18 were not in the repo; this is my census of the copies that exist. Items the Demo invents (agent claim, launch availability, update phases) are scripting, not copies. |
| Rule return shape | `tasks.rs` maps `Conflict` -> `Invalid`; store uses `Conflict`; Demo uses `Invalid` | Rules return `String`/`Option<String>`; each side picks the kind; the contract suite pins `Invalid` at the seam. The proposal said "get pinned"; nothing pinned them before. |
| `queued_reason`, `unknown_worktree_refusal` | both already in `keitora_tasks::dispatch` and used by `keitora-core/src/drive/request.rs`, `gpui/backend/src/tasks.rs`, `src-tauri/src/dispatch.rs` | R12 says "go into rules": they are **moved** with a `pub use` left in `dispatch.rs` (no caller churn). |
| Contract `Subject` | `contract.rs`, `contract_flows.rs`, `settings_contract.rs`, `updates_contract.rs` | One struct with the union of fields; every maker takes `&World`. The proposal's claim that the macros share `fn(&World) -> Subject` is inaccurate today (only `backend_contract!` does); fixed here. |
| Test counts | counted per `macro_rules!` | 58 + 21 + 12 + 4 = 95 (not "97+6"); 99 after four perf tests; 102 with three kind-pinning tests. |
| Cross-doc: 04's dependency claim | `gpui/terminal/src/source/mod.rs` `TerminalSource`, `gpui/stream/src/port.rs` `StreamPort` | 04's "surfaces depends on neither live nor terminal" cannot hold: `impl TerminalSource for PaneSource` needs `keitora-terminal`. Take the edge `surfaces -> terminal, stream`; 06 keeps terminal free of surfaces. 04 needs the correction. |
| Cross-doc: 07 vs 05 | 07 section "Out of scope for W8" | 05's earlier "view call sites are edited once" is true only for the three W8 views; migration table lists the rest. |
| Cross-doc: overview order | numbered list (W10b step 9, W7 step 10) vs constraint "package renames after W7" | This doc follows the numbered list (final names). If the constraint wins, read `keitora_surfaces` as `keitora_ui_backend_api` (and live/demo as `keitora-ui-backend`/`-mock`); nothing else changes. |
| R-calls | | None found factually wrong. R11's `ui_stub` wording is not implementable as stated (see above). R12's "dispatch gate" needs `Gate` and its `agent` parameter from W2-4; sequenced. |
| Open risks | | (a) `Live::open` is the single constructor W1/W2/W4 each touch; rebase before commit 15. (b) The perf overlay's behaviour on a held lease changes (no renew timer in the app); the overlay test must run over the Demo's holder count. (c) The three kind-pinning tests may expose a live path that returns `Failed`/`NotFound` for a refusal; fix there, not in the test. (d) B4's `perf_overlay.rs` name collision with surfaces `PerfLease` ends when commit 4 deletes `perf_lease.rs`. (e) The adapter has ~90 forwarders; keep it mechanical and delete it in commit 17. |

> **Reconciled:** where this doc conflicts with [00-overview.md § Cross-doc reconciliation](00-overview.md#cross-doc-reconciliation-singletonize-authoritative), the overview rulings (X1–X16) win.
