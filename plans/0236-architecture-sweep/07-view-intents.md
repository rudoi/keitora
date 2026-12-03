# 07 View intents (W8)

## Goal

Views stop calling the backend directly; they emit intents, and a controller beside `store.rs` runs the calls and folds the results into the store (D11: turn view orchestration into intents on the store). Three views are in scope: the rail, the board and the banner stack. W8 moves the Surface calls and the pending state out of them. It does not touch rendering.

## Context

| # | Question | Decision |
|---|---|---|
| D11 | Extra depth in this PR | Split the model crate. Split `Backend` by Surface. Turn view orchestration into intents on the store. Move harness modes out of the shipping CLI. |

Risk quoted from the proposal: **W8 balloon risk.** `rail.rs` is 2922 lines and `focus/mod.rs` 2678 (at `02a51945`). Limit W8 to moving the Surface calls and pending state. Leave rendering untouched.

R10 notes that events cross Surfaces and that one function folds them all: `route_event` in `store.rs` (R10 cites `store.rs:264`; the function is at `store.rs:265` on `02a51945`, so refer to it by symbol). W8 keeps `route_event` as the only event fold and adds the intent fold beside it.

**Path note.** Every path below is written as on `02a51945` (`gpui/app/src/...`). W10a moves the crate to `crates/keitora-app/src/...` and W7 moves the view logic from the model crate into it before W8 starts; the relative path inside the crate does not change. At W8 time `LatestWins`/`Submit` (today `gpui/model/src/rail_order.rs`) live in the app crate; import them from wherever W7 put them. Use the symbol, not the file, when searching.

## Design

### 1. What the views call today (inventory, `02a51945`)

Backend calls made from `rail.rs`, `focus/mod.rs` and `board/mod.rs`, plus `banners.rs` (four calls, same pattern). "State" is what the view owns while the call is out. Every row here becomes an intent.

**`rail.rs` (`RailView`).**

| # | Call site (fn) | Backend call | State owned during the call | Today's outcome handling |
|---|---|---|---|---|
| R1 | `RailView::new`, event loop | `subscribe`, `load_all(initial_reads())`, then `load_all(route_event(ev).reads)` | `loaded` flag | `apply(ups)` |
| R2 | `RailView::new`, `opts.poll` loop | `load_all([Read::Activity])` every `ACTIVITY_POLL` | none | `apply(ups)` |
| R3 | `save_order` | `reorder_projects(&order)` in a loop | `reorder: LatestWins<Vec<String>>`, `reorder_task`, `reorder_error` | on `Err`: toast, `reorder_error`, `store.rollback_order(order)` |
| R4 | `switch_to` | `set_active_project(key)` | pending focus/action already in `RailStore` (`Pending`) | `Ok` and not quiet: info toast; `Err`: `store.drop_pending(key)` and failure toast |
| R5 | `call` for `run_kill` (Restart / Fresh) via `launch_call` | `session_restart(resolved, worktree, fresh)` | none (the pane overlay store keeps the failure) | clear launch failure first; on `Err`: failure toast and `launch_failed` on the pane overlay store |
| R6 | `run_kill` Terminate | `session_terminate(resolved, worktree)` | none | clear launch failure; on `Err`: failure toast with prefix `Could not terminate {worktree}` |
| R7 | `recovery_start_fresh` | `recovery_start_fresh(resolved, worktree)` after a confirm | none | `Ok(true)`: done; otherwise falls back to `run_kill(Fresh)` |
| R8 | `transfer`, branch with no `PaneOverlayStore` | `pane_overlay_store::start(...)` (`transfer_worktree` / `switch_worktree_cli`) | none (the store branch hands the work to `PaneOverlayStore::begin`) | failure toast |
| R9 | `drive_action` | `drive_pause`, `drive_release`, take-over via the drive menu | none | `Ok(0)` take-over: info toast; `Ok(n)`: success toast; `Err`: failure toast |
| R10 | `remove_project` | `remove_project(key)` after a confirm | none | `Ok`: `store.update_expanded(forget)` and success toast; `Err`: failure toast |
| R11 | `pick_project_item` Reveal | `reveal_project_root(key)` | none | failure toast |
| R12 | `open_lane` | `open_worktree_folder` / `open_worktree_shell` | none | failure toast |
| R13 | `open_settings` on a root rail, `deps_action` on a root rail | `ui_stub(UiStub::OpenSettings(section))`, `ui_stub(UiStub::Deps(..))` | none | failure toast |
| R14 | `menu_opened` (worktree menu) | `load_all([Read::Providers])` | none | `apply(ups)` |
| R15 | `refresh_daemon` | `load_all([Read::Daemon])` | none | `apply(ups)` |
| R16 | `restart` (daemon restart or "restart to finish") | `daemon_restart()` or `deps_restart_to_finish()` | `restart_pending` (view bool), `store.ui.restart_requesting`, `restart_watch` (timer) | failure toast with a prefix; `Update::Deps` applied; flags cleared |

Not backend calls, left alone: `create_worktree` (the dialog `dialog::create_worktree::ask` owns its own backend handle, see the out-of-scope list), `reveal_selected` and `watch_restart` (timers), `hint_action` (timer).

**`focus/mod.rs` (`FocusShell`).** One call only: `recovery_request`, arm `PaneRequest::RecoveryFocus`, calls `recovery_focus(resolved, worktree)` and toasts `Could not resume {worktree}` on failure. It becomes `RailIntent::RecoveryFocus`, run by the rail's controller (the other arm, `RecoveryStartFresh`, already goes through `RailView::recovery_start_fresh`). Every other `backend.clone()` in `focus/mod.rs` is a handle passed into a child (the banner stack, the deps controller, the board, the diff view, the agent update dialog, the perf overlay) and is not a call.

**`board/mod.rs` (`BoardView`).**

| # | Call site (fn) | Backend call | State owned during the call | Today's outcome handling |
|---|---|---|---|---|
| B1 | `BoardView::new` | `tasks_writable()`, `subscribe()` | `read_only` | `store.set_read_only`, event loop reloads on `TasksChanged` |
| B2 | `reload` | `board_snapshot()` | `load: Option<Task>` (latest wins, an older read is dropped) | `store.apply_snapshot` or `store.read_failed`, then `sync` |
| B3 | `claim` | `task_claim(id, actor)` | `inflight: HashSet<i64>` | `Ok`: `reload`; `Err`: `store.set_error(Some(msg))` |
| B4 | `release` | `task_release(id)` | `inflight` | `Ok`: `reload`; `Err`: `action_failed` |
| B5 | `dispatch` | `dispatch_apply(worktree, id)` | `inflight` | `classify_dispatch`: `Injected` -> `fly_in`; `Queued` -> keyed info toast; then `reload`; `Err`: `action_failed` |

**`banners.rs` (`BannerStack`).**

| # | Call site (fn) | Backend call | State owned during the call | Today's outcome handling |
|---|---|---|---|---|
| N1 | `BannerStack::new` | `daemon_recovery()`, `agent_updates_status()` seeds, `subscribe()` | `recovery`, `recovery_seen`, `agent`, `run_seq`, `runs` | a seed applies only if no event of its kind arrived first |
| N2 | `check_agents` | `agent_updates_check(true)` | `checking` | `Ok`: `agent = Some(snapshot)`; `Err`: failure toast `Agent update check failed`; `checking = false` |
| N3 | `skip` | `agent_update_skip(cli, version)` | none | `Ok`: `agent = Some(snapshot)`; `Err`: toast `Could not skip` |
| N4 | `restart` | `agent_update_restart(cli)` | `outcome_dismissed` (set before the call) | `Ok(empty)`: info `No {cli} sessions to restart`; `Ok(keys)`: info `Restarting {n} {cli} session(s)`; `Err`: toast `Could not restart` |
| N5 | `resume` | `recovery_resume_now()` | none | `Err`: toast `Resume failed` |

**Out of scope for W8 (still hold an `Arc<dyn Backend>`; W6 edits them, see Interfaces):** `pane_overlay_store.rs` (already a store; it owns transfers), `updates.rs` / `UpdatesStore` (already a store), `deps_ctl.rs` (`DepsController`, already a controller over the rail store), `diff/mod.rs`, `settings/*`, `dialog/*` (`add_project`, `agent_update`, `create_worktree`, `deps_upgrade`, `task_form`, `worktree_picker`), `board/inspector.rs` (`task_get`, `task_delete`, claim/done/unclaim as the actor), `board_perf.rs`, `perf_lease.rs`, `perf_overlay.rs`, `shell/close.rs` (`ui_stub(UiStub::QuitForUpdate)`), `focus/session_smoke.rs`, `focus/sandbox.rs`, `theme.rs`. Choice: these stay on the backend until W6 because each is a self-contained dialog, a smoke harness or an existing store, and pulling them in is the balloon the proposal warns about.

### 2. New types and files (all in the app crate, `gpui/app/src/`)

| File | New items |
|---|---|
| `intent.rs` | `Notice`, `Notice::show(self, cx: &mut App)`, `Notice::failure(prefix: Option<&str>, e: &BackendError)` |
| `rail_controller.rs` | `RailIntent`, `Done`, `Settled`, `RailController`, `Folded` |
| `board/controller.rs` | `BoardIntent`, `BoardDone`, `BoardController` |
| `banner_store.rs` | `BannerStore`, `BannerIntent`, `BannerDone`, `BannerController` |
| `rail_controller_tests.rs`, `board/controller_tests.rs`, `banner_store_tests.rs` | the moved behaviour tests (section 5) |

`intent.rs` is the only new shared file. It holds the one thing all three views share, a description of a toast the view raises:

```rust
/// What a settled intent asks the view to tell the user (the view is the only caller of `show`).
pub(crate) enum Notice {
    Toast(Toast),                                  // info / success built by the fold
    Failure { prefix: Option<String>, error: BackendError },
}
impl Notice { pub(crate) fn show(self, cx: &mut App); }   // Toast -> toast::show; Failure -> toast::failure(cx, prefix.as_deref(), &error)
```

**Rail.** `rail_controller.rs`:

```rust
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum RailIntent {
    SwitchProject { key: String, quiet: bool },                    // R4
    SaveOrder { order: Vec<String> },                              // R3
    SessionRun { kind: SessionKill, resolved: String, worktree: String },  // R5, R6 (Restart, Fresh, Terminate)
    StartFresh { resolved: String, worktree: String },             // R7, after the confirm
    RecoveryFocus { resolved: String, worktree: String },          // focus/mod.rs
    Drive { item: DriveMenuItem, resolved: String, driven: String, driver: String },   // R9
    TransferDirect { resolved: String, worktree: String, to: CliKind, mode: TransferMode }, // R8
    RemoveProject { key: String },                                 // R10, after the confirm
    RevealProject { key: String },                                 // R11
    OpenLane { key: String, name: String, target: OpenTarget },    // R12
    UiStub(UiStub),                                                // R13
    RestartDaemon { finish: bool },                                // R16, after the confirm
}

pub(crate) enum Done {                      // the typed result of the call(s)
    Unit(Result<(), BackendError>),
    Launched(Result<u64, BackendError>),
    Count(Result<u32, BackendError>),       // Drive: how many sessions the action touched
    Fresh(Result<bool, BackendError>),      // StartFresh: whether recovery took it
    Deps(Result<DepsStatus, BackendError>), // RestartDaemon{finish:true}
}

pub(crate) struct Settled { pub intent: RailIntent, pub done: Done }

pub(crate) struct RailController { backend: Arc<dyn Backend> }
impl RailController {
    pub fn new(backend: Arc<dyn Backend>) -> Self;
    pub fn subscribe(&self) -> BoxStream<'static, Event>;              // the existing backend.subscribe()
    pub fn read(&self, reads: Vec<Read>) -> BoxFuture<'static, Vec<Update>>;   // wraps load_all (R1, R2, R14, R15)
    pub fn run(&self, intent: RailIntent) -> BoxFuture<'static, Settled>;      // the one place a RailIntent becomes a Backend call
}
```

`run` holds no state and raises no toast. Its `match intent` is the only code that names `Backend` methods for the rail; `SessionRun` maps to `session_restart(.., false)`, `session_restart(.., true)` or `session_terminate`, `StartFresh` to `recovery_start_fresh`, `TransferDirect` to `pane_overlay_store::start`, `RestartDaemon{finish:true}` to `deps_restart_to_finish`, `RestartDaemon{finish:false}` to `daemon_restart`, `UiStub` to `ui_stub`.

The fold lives on `RailStore` in `store.rs`, beside `apply`:

```rust
pub struct Begun { pub changes: Changes, pub run: bool }          // run=false: the intent is refused or coalesced, do not call
pub struct Folded {
    pub changes: Changes,
    pub notices: Vec<Notice>,
    pub follow: Vec<RailIntent>,        // a settled intent that asks for another (StartFresh refused -> SessionRun Fresh)
    pub launch: Option<LaunchEffect>,   // pane overlay store work, applied by the view (see below)
}
pub enum LaunchEffect { Clear { key: String }, Failed { key: String, cli: CliKind, message: String, fresh: bool } }

impl RailStore {
    pub fn begin(&mut self, intent: &RailIntent) -> Begun;       // sets pending state before the call
    pub fn settle(&mut self, settled: Settled) -> Folded;        // folds the result; the only place outcomes become state
}
```

`begin`/`settle` decisions per intent (the whole fold, so no rule is left to the implementer):

| Intent | `begin` | `settle` |
|---|---|---|
| `SwitchProject{key, quiet}` | nothing | `Ok` and `!quiet`: `Notice::Toast(Toast::info(switched_to(key)))`. `Err`: `drop_pending(key)` and `Notice::Failure{prefix:None}` |
| `SaveOrder{order}` | `reorder.submit(order)`: `RunNow` -> `run=true`; `Queued` -> `run=false` (replaces any waiting order) | `Err`: `reorder_error = Some(msg)`, `rollback_order(order)`, `Notice::Failure{prefix:None}`. Then `reorder.finish()`: `Some((_, next))` -> `follow = [SaveOrder{next}]` **without** a second `submit` (the waiting order is already the next run) |
| `SessionRun{kind, ..}` | `Restart`/`Fresh`/`Terminate`: `launch = Some(Clear{key: transfer_key(resolved, worktree)})` | `Err`: `Notice::Failure{prefix}` where the prefix is `Some("Could not terminate {worktree}")` for `Terminate` and `None` otherwise; for `Restart`/`Fresh` also `launch = Some(Failed{.., fresh: kind == Fresh})` using `lane(..).cli` (none if the lane is gone) |
| `StartFresh` | nothing | `Fresh(Ok(true))`: nothing. Otherwise `follow = [SessionRun{kind: Fresh, ..}]` |
| `RecoveryFocus` | nothing | `Err`: `Notice::Failure{prefix: Some("Could not resume {worktree}")}` |
| `Drive{item, ..}` | nothing | `Count(Ok(0))` with `TakeOver`: `Toast::info(drive_action_toast(..))`; `Ok(n)`: `Toast::success(..)`; `Err`: failure |
| `TransferDirect` | nothing | `Err`: failure |
| `RemoveProject{key}` | nothing | `Ok`: `update_expanded(forget)`, `Toast::success("Removed {key} from the registry.")`. `Err`: failure |
| `RevealProject`, `OpenLane`, `UiStub` | nothing | `Err`: failure |
| `RestartDaemon{finish}` | `restart_pending` already true (moved into `UiState`, see state moves); `set_restart_requesting(true)` | `Deps(Ok(d))`: `apply(Update::Deps(d))`; `Err`: failure with prefix `Could not restart herdr` (finish) or `Could not restart daemon`; both: `restart_pending = false`, `set_restart_requesting(false)`; an `Err` while a restart watch runs also reports `ok = false` so the view stops the watch |

**View side (`rail.rs`).** One entry point replaces the 18 `cx.spawn` bodies that call the backend:

```rust
fn dispatch(&mut self, intent: RailIntent, cx: &mut Context<Self>) {
    let begun = self.store.begin(&intent);
    self.sync(begun.changes, cx);
    if !begun.run { return; }
    let run = self.controller.run(intent);
    cx.spawn(async move |this, cx| {
        let settled = run.await;
        let _ = this.update(cx, |v, cx| v.settled(settled, cx));
    }).detach();
}
fn settled(&mut self, s: Settled, cx: &mut Context<Self>) {
    let f = self.store.settle(s);
    self.sync(f.changes, cx);
    for n in f.notices { n.show(cx); }
    if let Some(l) = f.launch { apply_launch(l, cx); }     // PaneOverlayStore: clear_launch / launch_failed
    for next in f.follow { self.dispatch(next, cx); }
}
```

`reorder_task` (the one task that loops) disappears: `SaveOrder` coalescing is `LatestWins` inside the store and the loop is the `follow` list. `RailView` keeps `self.backend` only to build the controller and hand it to `create_worktree`'s dialog; it stops calling `self.backend.<method>`.

**State moves into `RailStore`:** `reorder: LatestWins<Vec<String>>`, `reorder_error: Option<String>` (view getter `reorder_error()` keeps its name and reads the store), `restart_pending: bool` (next to `ui.restart_requesting`). Stay in the view: `reorder_task` is deleted, `restart_watch`, `hint_timer`, `reveal` (timers and GPUI tasks), `dialogs`, `loaded`.

**Events and subscription.** Views still receive results the way they do now, through the store and `RailEvent`:

1. The feed stays a pair of tasks in `RailView::new`: `controller.subscribe()` before the first `controller.read(initial_reads())`, then `while let Some(ev) = events.next().await { let (ups, reads) = route_event(ev); ups.extend(controller.read(reads).await); view.apply(ups) }`. No change to ordering.
2. Intent results fold in `RailView::settled`; `sync(changes)` notifies exactly the changed groups as now.
3. Other views observe the store, not the controller: the focus shell keeps `RailEvent` (`cx.subscribe(&rail, ..)`) and `cx.observe(&rail, ..)`. `DepsController` keeps reading the rail's store.

**Board.** `board/controller.rs`:

```rust
pub(crate) enum BoardIntent {
    Reload,
    Claim { id: i64, actor: String },
    Release { id: i64 },
    Dispatch { worktree: String, id: i64 },
}
pub(crate) enum BoardDone {
    Snapshot(Result<BoardSnapshot, BackendError>),
    Claimed(Result<TaskWithDeps, BackendError>),     // whatever task_claim returns; only Ok/Err is read
    Released(Result<(), BackendError>),
    Dispatched(Result<DispatchOutcome, BackendError>),
}
pub(crate) struct BoardController { backend: Arc<dyn Backend> }
impl BoardController {
    pub fn new(backend: Arc<dyn Backend>) -> Self;
    pub fn writable(&self) -> bool;                 // tasks_writable()
    pub fn subscribe(&self) -> BoxStream<'static, Event>;
    pub fn run(&self, intent: BoardIntent) -> BoxFuture<'static, (BoardIntent, BoardDone)>;
}
```

(`TaskWithDeps` and `DispatchOutcome` stand for whatever `claim_task` and `dispatch_apply` return on `02a51945`; copy the real types from `Backend::task_claim` / `dispatch_apply`.) `BoardStore` (`board/store.rs`) gains the pending state and the fold:

```rust
pub struct BoardBegun { pub changes: BoardChanges, pub run: bool }
pub struct BoardFolded { pub changes: BoardChanges, pub notices: Vec<Notice>, pub fly_in: Option<(i64, String)>, pub reload: bool }
impl BoardStore {
    pub fn begin(&mut self, intent: &BoardIntent) -> BoardBegun;     // Claim/Release/Dispatch: run=false when read_only or the id is inflight; else inflight.insert(id) and set_error(None)
    pub fn settle(&mut self, intent: BoardIntent, done: BoardDone) -> BoardFolded;  // inflight.remove(id); the fold of B2..B5 above
}
```

`inflight: HashSet<i64>` and `read_only` move from `BoardView` into `BoardStore` (it already holds `set_read_only`). `reload` keeps "latest read wins": `BoardView.load: Option<Task<()>>` stays (dropping the task cancels the older read; it is a GPUI task, not state). The fold of `Dispatched` uses the existing `classify_dispatch` and `DispatchEffect`; `fly_in(id, worktree)` and the keyed `QUEUED_TOAST` toast stay in the view because they need the window (`fly_in` animates). `BoardFolded.notices` carries the queued toast (`Toast::info(line).key(QUEUED_TOAST)`) and `action_failed` messages.

**Banners.** `banner_store.rs`:

```rust
pub(crate) enum BannerIntent { CheckAgents, SkipAgent { cli: CliKind, version: String }, RestartAgents { cli: CliKind }, ResumeNow }
pub(crate) enum BannerDone {
    Snapshot(Result<AgentUpdatesSnapshot, BackendError>),   // CheckAgents, SkipAgent
    Restarted(Result<Vec<SessionKey>, BackendError>),
    Unit(Result<(), BackendError>),
}
pub(crate) struct BannerStore { recovery, recovery_seen, agent, later: LaterMap, run_seq, runs, checking, outcome_dismissed }
pub(crate) struct BannerController { backend: Arc<dyn Backend> }   // subscribe, seeds, run(intent)
impl BannerStore {
    pub fn begin(&mut self, intent: &BannerIntent) -> bool;                   // CheckAgents: false when checking, else checking=true; RestartAgents: outcome_dismissed=true
    pub fn settle(&mut self, intent: BannerIntent, done: BannerDone) -> Vec<Notice>;
    pub fn apply_event(&mut self, ev: &Event) -> bool;                        // the event fold today in the `events` task of BannerStack::new
    pub fn seed_recovery(&mut self, r: DaemonRecovery);                       // only when !recovery_seen
    pub fn seed_agent(&mut self, a: AgentUpdatesSnapshot);                    // only when agent.is_none()
}
```

`BannerStack` keeps rendering, `stops`, `height`, `renders`, `links` and its `UpdatesStore` observation; it holds a `BannerStore` and a `BannerController`. Toast texts are unchanged: `Agent update check failed`, `Could not skip`, `No {cli} sessions to restart`, `Restarting {n} {cli} session(s)`, `Could not restart`, `Resume failed`.

### 3. Controller location and naming (decision)

Beside `store.rs` in `gpui/app/src/`: `rail_controller.rs`, `board/controller.rs` (beside `board/store.rs`), `banner_store.rs`. The names are `RailController`, `BoardController`, `BannerController`. `DepsController` (`deps_ctl.rs`) already exists and is a different thing (it reads the rail store and issues deps calls with dialogs); it is not renamed and not folded in. One shared controller type was rejected: the three views have different intents and different stores, and a generic one needs a trait that W6 would have to unpick.

### 4. W6 interplay

W6 splits `Backend` into Surfaces. After W8, each controller's `run` (plus `subscribe`, `read`, `writable`) is the only place that names a `Backend` method for these three views. W6 then edits `RailController::run`, `BoardController::run`, `BannerController` and nothing in the views. The calls W8 leaves in the out-of-scope list are W6's to edit (list in Interfaces).

### 5. Tests: which move

**Rule.** A test moves to a store or controller test when it asserts only (a) the sequence of backend actions the `MockBackend` recorded (`r.actions()`), (b) the store's state after a result (order, pending, flags, selected lane), or (c) the text and tone of a toast. It needs no window: build `RailStore` (or `BoardStore`, `BannerStore`), call `begin`, drive `RailController::run` with `MockBackend` through `futures::executor::block_on`, feed the `Settled` to `settle`, assert on `Folded`. Timers use `ManualTimer`. A test stays a window test when it uses `VisualTestContext`/`TestAppContext` rendering, key or pointer simulation, focus, element ids or bounds, a dialog host (the confirm itself), or a screenshot. A mixed test is split: the window half stays, the behaviour half moves under a new name; do not weaken the window half.

Examples (names as on `02a51945`; the destination names are the new behaviour-named tests):

| Today | Moves to | New test name |
|---|---|---|
| `rail_tests.rs::a_failed_save_rolls_the_order_back` (behaviour half) | `store.rs` tests | `a_failed_order_save_restores_the_backends_order_and_reports_the_error` |
| `rail_tests.rs::a_failed_keyboard_save_rolls_the_order_back` (behaviour half) | `store.rs` tests | `a_failed_order_save_reports_the_same_whether_the_drop_came_from_pointer_or_keyboard` |
| none today (new) | `store.rs` tests | `a_second_drop_while_a_save_runs_replaces_the_waiting_order_and_only_the_latest_runs` |
| `rail_tests.rs::a_switch_says_so_but_a_lane_picked_in_another_project_doesn_t` | `rail_controller_tests.rs` | `a_loud_switch_toasts_and_a_quiet_one_does_not` |
| `rail_tests.rs::lane_actions_toast_their_result_or_their_failure` | `rail_controller_tests.rs` | `lane_actions_settle_into_a_success_or_a_failure_notice` |
| `rail_tests.rs::recovery_start_fresh_always_asks_and_falls_back_to_a_fresh_restart` (fallback half) | `rail_controller_tests.rs` | `a_refused_start_fresh_follows_up_with_a_fresh_restart` (the ask half stays) |
| `rail_tests.rs::the_deps_line_restarts_to_finish` (call half) | `rail_controller_tests.rs` | `restart_to_finish_applies_the_returned_deps_and_clears_the_pending_flag` |
| `rail_tests.rs::the_dock_restart_flow_and_stubs` (the three `Action::Stub` assertions: `OpenSettings(General)`, `OpenSettings(Health)`, `Deps("upgrade")`) | `rail_controller_tests.rs` | `a_root_rails_settings_and_deps_buttons_record_their_stubs` |
| `board/tests.rs::a_failed_claim_shows_the_error_inline` | `board/controller_tests.rs` | `a_failed_claim_sets_the_inline_error_and_frees_the_task` |
| `board/tests.rs::claim_and_release_round_trip` | `board/controller_tests.rs` | `a_claim_then_a_release_reloads_after_each` |
| `board/tests.rs::the_ready_card_dispatches_and_flies_in_until_the_agent_claims_it` (call half) | `board/controller_tests.rs` | `an_injected_dispatch_asks_for_a_fly_in_and_a_queued_one_toasts` (the fly-in animation half stays) |
| `banners_tests.rs::skip_replaces_the_snapshot` | `banner_store_tests.rs` | same name |
| `banners_tests.rs::a_failed_skip_toasts` | `banner_store_tests.rs` | same name |
| `banners_tests.rs::resume_calls_the_backend` | `banner_store_tests.rs` | same name |
| `banners_tests.rs::a_failed_resume_toasts` | `banner_store_tests.rs` | same name |
| `banners_tests.rs::the_outcome_row_restarts_and_toasts_the_count` (count and toast half) | `banner_store_tests.rs` | `a_restart_reply_names_how_many_sessions_it_restarts` |
| `focus/tests/recovery_panes.rs::a_suspended_pane_resumes_on_its_button_a_click_or_focus` | stays; its recorded `Action::RecoveryFocus` assertion keeps working through the controller | n/a |

Stay window tests: everything that checks drawing or focus (`the_stack_renders_only_on_its_own_changes`, the banner Tab/landing tests, `a_keyboard_reorder_is_announced`, `a_pointer_reorder_is_announced`, `dropping_a_dragged_header_reorders_and_saves` for its gesture half, `killing_a_running_session_asks_first_and_an_ended_one_does_not` for the confirm). `a_watched_restart_toasts_its_outcome` and the pure `route_event` tests already run without a window and do not move. `banners_tests.rs::check_asks_the_backend_and_toasts_a_failure` belongs to `UpdatesStore::check` (it calls `store.update(cx, |s, cx| s.check(cx))`), which is out of scope; it stays. New cases beyond the moved ones: one per row of the fold table that no moved test covers (at least `StartFresh` refused, `RemoveProject` success forgets the open state, `RestartDaemon` refused while a watch runs, `Dispatch` ignored while the id is in flight, `Claim` refused when read-only, a banner `CheckAgents` ignored while `checking`).

### 6. Commit boundaries (each builds and runs `cargo test -p` for the app crate)

1. `refactor(app): add the intent notice and the rail controller` : `intent.rs`, `rail_controller.rs`, `RailStore::begin/settle`, `Begun/Folded/LaunchEffect`, the store-side state fields; `rail_controller_tests.rs` and the new store tests. No view change.
2. `refactor(app): run the rail's backend calls through its controller` : `rail.rs` (all of R1-R16 through `dispatch`/`settled`), `focus/mod.rs` (`RecoveryFocus`), tests moved per section 5.
3. `refactor(app): move the board's pending calls into its store and controller` : `board/controller.rs`, `BoardStore::begin/settle`, `board/mod.rs`, board test moves.
4. `refactor(app): move the banner stack's state and calls into a store` : `banner_store.rs`, `banners.rs`, `banners_tests.rs` moves.

After commit 2, `git grep -n "self.backend\." -- gpui/app/src/rail.rs gpui/app/src/board/mod.rs gpui/app/src/banners.rs` must show only handle passing (`create_worktree`'s dialog) and no method call.

## Interfaces with other docs

- Needs [06-model-split.md](06-model-split.md) (W7 -> W8): view logic and types are at their new homes first; `Update`, `Read` and `RailStore` are untouched by W7.
- Needs [09-layout-tauri-preview.md](09-layout-tauri-preview.md) (W10a path moves land before W7): paths in this doc are relative to the app crate.
- Provides to [05-surfaces-and-demo.md](05-surfaces-and-demo.md): W8 runs over today's trait so the view call sites are edited once; W6 then changes only `RailController::run`, `BoardController::run`, `BannerController`. W6 must also edit the out-of-scope direct callers in section 1 (`pane_overlay_store`, `UpdatesStore`, `DepsController`, `diff/mod.rs`, `settings/*`, `dialog/*`, `board/inspector.rs`, `board_perf.rs`, `perf_lease.rs`, `perf_overlay.rs`, `shell/close.rs`, `focus/session_smoke.rs`, `focus/sandbox.rs`). 05 says "the view call sites are edited once": that holds for the three W8 views only. Cross-doc conflict, logged in the notes. `UiStub` (R13 here) disappears from the trait in W6 (Demo knob, R11): when that lands, `RailIntent::UiStub` and its two test assertions move to the Demo knob in the same W6 commit.
- [08-harness.md](08-harness.md): window-less behaviour tests drive the store and controller; the harness drives the same through `MockBackend`.

## Validation

- `#[cfg(test)]` coverage for intent folding in the store: one test per row of the fold tables above (rail, board, banner).
- Behaviour tests move per section 5; window tests that assert rendering stay.
- Every commit builds and runs the touched crates' tests.
- Before staging, these must all pass:
- `cargo test --workspace`
- `cargo clippy --workspace --all-targets -D warnings`
- the main-identity CI configuration (until W10 deletes the feature; it is gone by W8 if W10 landed first, in which case this line is a no-op)
- the slim `yarn test` (it is gone if W10 landed first, same rule)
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

11. **W8**: view intents over the existing trait.

Sequencing turns these into stage files and may re-cut boundaries. The constraints that must hold:
- W1 before W2.
- W5 before W4.
- W7 → W8 → W6.
- R16 before src-tauri is deleted.

## Singletonize notes

| # | Call | Source checked | Choice |
|---|---|---|---|
| 1 | Which call sites exist | `git grep` of `backend.` / `self.backend.` in `rail.rs`, `focus/mod.rs`, `board/mod.rs`, `banners.rs` on `02a51945`; read each `cx.spawn` | Inventory in section 1. `rail.rs` has 18 `cx.spawn` sites; the ones that reach the backend (directly, through `call`/`launch_call`, or through `load_all`) are rows R1-R16, and the rest are timers (`reveal_selected`, `hint_action`, `watch_restart`) or dialog awaits (`create_worktree`, `kill_session`). `focus/mod.rs` has one call (`recovery_focus`); `board/mod.rs` has four (`board_snapshot`, claim, release, dispatch). |
| 2 | One controller or three | the three views' intents and stores differ; `DepsController` already exists with a different meaning | Three small controllers (`RailController`, `BoardController`, `BannerController`) and one shared file `intent.rs` for `Notice` only. |
| 3 | Where the fold lives | `store.rs` already holds `route_event` and `apply`; `board/store.rs` already holds `set_error`, `read_failed` | `begin`/`settle` on `RailStore` and `BoardStore`; a new `BannerStore` because `BannerStack` has no store. |
| 4 | Toasts | `toast::show` / `toast::failure` need `cx` | The fold returns `Notice` values; only the view calls `Notice::show`. This makes every toast text testable without a window. |
| 5 | Out-of-scope views | list in section 1 | They keep `Arc<dyn Backend>` until W6. Rejected: pulling in dialogs and the diff view (balloon). |
| 6 | `SaveOrder` loop | `save_order` loop plus `LatestWins::finish()` | Replaced by `follow` returned from `settle`; `reorder_task` is deleted. `LatestWins` stays the coalescing rule, now inside the store. |
| 7 | Event loop and poll stay in the view | `RailView::new` | They call `controller.subscribe()` and `controller.read(..)`. The poll uses the GPUI timer today and keeps it (tests advance it with the GPUI clock). |
| 8 | Stale R10 line | `route_event` is at `store.rs:265` | Referenced by symbol. |
| 9 | `check_asks_the_backend_and_toasts_a_failure` | the test calls `UpdatesStore::check` | Stays; it is not a banner-stack call. |

Open risks:
- **Cross-doc conflict with 05**: 05 and the proposal say W6 changes only the controllers' calls. That is true for the three W8 views and false for the dialogs, diff view, settings, overlays and perf views (about 14 files hold a backend handle). W6 must budget those edits, or W8 must grow. Chosen: leave W8 tight and fix the wording in 05.
- The exact return types of `task_claim` and `dispatch_apply` are copied from the trait at implementation time.
- `RestartDaemon` is the most state-heavy intent (a confirm, a pending flag, a restart watch, `Update::Deps`); its dialog await and the watch stay in the view, and only the call and flags move. If the split proves awkward, keep `restart` on the old shape and ship the other intents; its tests are listed under commit 2 and can wait.
- The mixed tests in section 5 must be split by hand; a test that loses its window half silently is the main regression risk.

> **Reconciled:** where this doc conflicts with [00-overview.md § Cross-doc reconciliation](00-overview.md#cross-doc-reconciliation-singletonize-authoritative), the overview rulings (X1–X16) win.
