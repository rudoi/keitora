# #114 research — the task board on `--backend real`

Read-only survey, gpui-poc branch at `35324354`. Every `file:line` is in this worktree.

## 1. The GPUI `Backend` task surface

**Trait methods** (`gpui/backend/src/backend.rs`), all `BackendFuture<_>`:

| Method | Line | Returns (model, `gpui/model/src/tasks.rs` unless noted) |
|---|---|---|
| `active_tasks()` | 218 | `Vec<ActiveTask>` (`types.rs:199`: worktree, id, title) |
| `board_snapshot()` | 224 | `BoardSnapshot {project, tasks: Vec<TaskWithDeps>, reservations}` (:243) |
| `tasks_revision()` | 226 | `String` |
| `task_claim(id, actor)` | 316 | `ClaimResult {outcome: Claimed/AlreadyYours/Unverified, task}` (:253-267) |
| `dispatch_apply(worktree, task_id)` | 320 | `DispatchOutcome {dispatched, reason}` (:272); `ALREADY_DISPATCHED` |
| `task_release(id)` | 323 | `()` |
| `task_get(id)` | 331 | `Option<TaskDetail {task, deps: Vec<DepNode>, logs: Vec<LogEntry>}>` (:164-190) |
| `task_new(title, description, Priority, tags)` | 333 | `Task` (:79) |
| `task_update(id, TaskUpdatePatch)` | 341 | `()`; patch (:202) is title/description/priority/status/branch/pr_url |
| `task_done(id, actor)` | 344 | `DoneResult {task, unblocked}` (:195) |
| `task_unclaim(id, actor)` | 346 | `()` |
| `task_delete(id)` | 348 | `()` |

`load_board` (:398) just calls `board_snapshot`. There is **no dependency add/remove and no
activity-log write on the trait**. Dependencies are read-only, through `TaskWithDeps.blocked_by/blocks`
and `TaskDetail.deps`. The activity log is read-only, through `TaskDetail.logs`. The Tauri app has no dep
commands either (registration `src-tauri/src/host.rs:2549-2562`); deps are CLI-only.

**Event:** `Event::TasksChanged` (`backend.rs:109`) maps `tasks://changed`. No payload.

**What `RealBackend` answers today.** Every task method is `not_yet(BOARD)` →
`Unavailable("the task board is not on the real backend yet")` (`real.rs:339`):
- `active_tasks` :662, `board_snapshot` :666, `tasks_revision` :670;
- `task_get` :730, `task_new` :734, `task_update` :744, `task_done` :748, `task_unclaim` :752,
  `task_delete` :756, `task_claim` :787, `task_release` :795;
- `dispatch_apply` :791 is `not_yet("dispatch")`.

The sink already maps `registry::TASKS_CHANGED` → `Event::TasksChanged` (`real.rs:242`). Today that
fires only from `emit_project_reseed` (`crates/keitora-core/src/projects/registry.rs:33`).

**How the mock implements them** (`gpui/backend/src/mock.rs`). The store lives on the project
fixture: `tasks`, `deps`, `logs` and `reservations` (`scenario.rs:90-104`).
- `board_idx` (:1141) serves the ready active project, else `Unavailable("…still loading")`.
- Reads:
  - `snapshot` :1150;
  - `active_tasks` :2820 (derived by `sync_tasks`, `scenario.rs:152`);
  - `tasks_revision` :2841 is a counter `task_rev`;
  - `detail` :1428: deps BFS to depth 10, sorted (depth, id); logs newest first, capped at 50 (:88-91).
- Writes:
  - `claim` :1313: assigned elsewhere / blocked → `Invalid`, then `active`;
  - `release` :1340: done/cancelled/backlog refused; logs `released` as `WRITER`;
  - `done` :1463: owner-only, idempotent when already done, computes `unblocked`;
  - `unclaim` :1499: owner-only;
  - `update` :1516: an empty patch → `Invalid("nothing to update")`; logs `updated <fields>`;
  - `delete` :1549: refused while depended on, with the store's text;
  - `new_task` :1568: `created_by = WRITER`.
- `WRITER = "keitora"` (:87) is the app identity for create, update, release and dispatch.
- Every write calls `tasks_changed` (:1193): bump the rev, `sync_tasks`, push **`TasksChanged` and
  `SessionsChanged`**.
- `dispatch` (:1237):
  - an unknown worktree → `NotFound`;
  - an idempotent re-apply → `dispatched: true, "already dispatched"`;
  - otherwise `assign_refusal` (:1203), then assigns;
  - it injects only when `connected() && available && !terminated && session Idle`: a reservation,
    a typed prompt, and the agent claims `CLAIM_TICKS` later (:1389);
  - otherwise it queues with `"<wt> busy — reserved"` / `"<wt> is terminated — reserved"` and no
    reservation (:1279-1290). **With `World::without_server()` the mock already takes the queue
    path**, which matches what the real backend must do.

**What the app calls, and when**
- `BoardView` (`gpui/app/src/board/mod.rs`):
  - its event pump re-reads only on `TasksChanged`, and only while shown (:202, :277);
  - `reload` → `board_snapshot` (:292); a snapshot for another project is dropped by the store
    (`tasks_for_project`, `tasks.rs:284`);
  - `claim` → `task_claim(id, actor)` (:447);
  - `release` → `task_release` (:457), then an explicit `reload`;
  - `dispatch` → `dispatch_apply` (:479), then fly-in or queued toast, then `reload`.
- The inspector (`board/inspector.rs`): `task_get` :159, `task_delete` :244, and
  `task_claim`/`task_done`/`task_unclaim` via `as_actor` (:195, :274-285).
- `TaskForm` (`dialog/task_form.rs`): `task_new` :310, `task_update` :321.
- The rail store (`app/src/store.rs`):
  - `Read::ActiveTasks` → `active_tasks` (:116), read on `ProjectChanged` (:154);
  - `TasksChanged` → re-read `ActiveTasks` and `Overview` (:175).
- **The actor is the rail's selected worktree** (`board_inputs`, `store.rs:856`). It is never a
  process-derived identity.
- **`tasks_revision` has no app caller** (grep of `gpui/app/src`). `resync_interval_for_backend`
  (`tasks.rs:317`) is unused in the app too. Only the contract touches the revision.

## 2. The Tauri side

`src-tauri/src/tasks.rs`. Every command opens the backend afresh through
`open_backend()` (:81):
- `keitora_tasks::resolve_active()` is the **process registry/env resolver**, banned in
  backend-real's `clippy.toml`;
- then `keitora_tasks::open_backend(&config)` (`crates/keitora-tasks/src/factory.rs:20`):
  - `"sqlite"` → `SqliteBackend::open(db_path)`, read-write, runs `init_schema`
    (`sqlite_backend.rs:388`);
  - `"github"` → `config.resolve_sidecar_path()`, which defaults to **`user_config_dir()/sidecars/<name>.db`**
    (`config.rs:1825-1845`, already banned) plus `GitHubBackend::open`, which does network/`gh` I/O.

| Command | Line | keitora-tasks call | Actor |
|---|---|---|---|
| `task_actor` | 141 | `current_worktree()` | **git toplevel of the process cwd** (`config.rs:3447`) |
| `tasks_revision` | 171 | `revision()` | — |
| `tasks_list` | 194 | `list(resolve_filter)` | — |
| `board_snapshot` | 219 | `board_snapshot(&filter)` (trait default `backend.rs:304` = `list` + `dispatched_reservations`); stamps `config.project.name` | — |
| `task_get` | 242 | `get` → `deps_tree` → `logs(id, 50)` | — |
| `task_claim` | 267 | `claim(id, actor)`; maps `ClaimOutcome::{Claimed,AlreadyYours,ClaimedUnverified}` | param |
| `task_done` | 293 | `set_done` | param |
| `task_unclaim` | 306 | `unclaim` | param |
| `task_delete` | 315 | `delete` | — |
| `task_release` | 324 | `release(id, actor)` + `dispatch_log_add(id, actor, "released", "")` | `current_worktree()` |
| `task_update` | 338 | `update(id, actor, &TaskUpdate)` (string priority/status) | `current_worktree()` |
| `task_new` | 347 | `create(actor, …, None)` | `current_worktree()` |

- `resolve_filter` (:182): a missing or `archive_days <= 0` filter takes `config.tasks.archive_days`.
  React passes `filter: null` (`src/lib/tasks.ts:146`).
- **No command emits an event.** Liveness comes entirely from the fs watcher, `start_tasks_watcher`
  (`host.rs:2170`):
  - it resolves the active project with `resolve_active()` (:2177);
  - it watches its DB directory, debounced 300 ms;
  - it opens `SqliteBackend::open` (RW, :2196) and `LocalStore::open` (RW);
  - `tasks://changed` fires when `revision_blocking()` moves (:2231), with payload `{revision}`;
    `sessions://changed` fires on the session revision.
- `revision_blocking` (`sqlite_backend.rs:617`) is `max(task_log.id):count(tasks):max(dispatch_log.id)`.
  **`LocalStore` has no read-only equivalent.** It has only `session_revision` (`local_store.rs:374`).
- Rail active tasks: Tauri has no `active_tasks` command. React derives them from the overview
  (`src/lib/railGroups.ts:273`), which core fills from `LocalStore::active_tasks()` read-only
  (`crates/keitora-core/src/projects/overview.rs:65`, `local_store.rs:287`).

**What moves vs what is called directly.** The task commands are thin adapters over `TaskBackend`.
`keitora-tasks` is Tauri-free, and `SqliteBackend`'s async fns run inline with no tokio
(`sqlite_backend.rs:370-378`, `1212+`), so `futures::executor::block_on` on the worker is fine.
backend-real can call keitora-tasks directly. The only logic that encodes behaviour, and so could drift:
- `resolve_filter`;
- `task_get`'s composition (log limit 50);
- release's extra audit row;
- dispatch's queued branch.

That is about 60 lines (see §5).

## 3. keitora-tasks API

- **`TaskBackend`** (`crates/keitora-tasks/src/backend.rs:222`):
  - `revision` :238, `get` :246, `list` :250, `logs` :259, `deps_tree` :263, `require` :272;
  - `board_snapshot` :304 (default);
  - `create` :324, `claim` :353, `unclaim` :362, `set_done` :373, `newly_unblocked_by` :383;
  - `cancel` :406, `delete` :419, `backlog` :425, `update` :434;
  - `add_dep` :450, `remove_dep` :454;
  - `assign` :472, `dispatch_reserve` :490 (default: `require` → `dispatch_log_latest_for` →
    `already_dispatched` → `assign`; never-Err-after-reserve);
  - `release` :518, `dispatch_log_add` :527, `dispatched_reservations` :552.
- **Errors** (:118-168): `NotFound(i64)` displays as "task #N not found". `Conflict(String)` carries the
  exact texts the mock copies, e.g. "task #N is already assigned to @x", "…is blocked by: #a", "…is not
  open (it is …)", "…cannot be released…" (`sqlite_backend.rs:691,703,1058-1102`), "nothing to update"
  (:875), and "task N is depended on by [..]" (`backend.rs:216`). The rest are `Config`, `Unauthorized`,
  `Unavailable`, `RateLimited`, `Timeout`, `Transient`, `Permanent` and `Serde`. The mapping to gpui is
  `NotFound`→`NotFound`, `Conflict`→`Invalid`, `Unavailable`→`Unavailable`, else `Failed`.
- **Model shapes.** `keitora_tasks::Task` has string `status`/`priority` (`model.rs:105`), and
  `TaskWithDeps` is `#[serde(flatten)]` (:121) like the gpui model (`tasks.rs:127`). `DepNode.depth` is
  `i64` against `u32`. `LogEntry` matches. So `map_one`/`map_rows` (`real.rs:350-360`) work. But
  **`map_rows` silently drops a row that doesn't map.** A task with an unknown status would vanish from
  the board, so prefer an error.
- **BoardSnapshot.** The core type is `{tasks, reservations}` with no project. The Tauri command adds
  `project = config.project.name`. The builder is ~10 lines, so there is no size risk.
- **Reservations** are open tasks whose latest `dispatch_log` row for their assignee is `'dispatched'`
  (`sqlite_backend.rs:1186-1195`). A queued reserve shows no `sent ✓`.
- **Path resolution and self-saves:**
  - `SqliteBackend::open(path)` and `LocalStore::open/open_read_only(path)` take explicit paths and
    resolve nothing. Both `open`s create the file and run the schema (they write).
  - `factory::open_backend` reaches `resolve_sidecar_path` for `github` → the live config home. **This
    must be banned.**
  - `current_worktree` / `git_toplevel` spawn git in the process cwd. These must be banned.
  - `effective_config(pref)` → `db_path`, normalized against the repo root with `~` expanded
    (`config.rs:2060`). A `~` path would reach the live home, but `filter_registry`'s `referenced_paths`
    includes the task DB (`config.rs:1762`, `sandbox.rs:394`), so such a project is dropped. **The
    `github` sidecar is not in `referenced_paths`**, so a sandbox `keitora.toml` with `backend = "github"`
    passes the filter.
- **The live-path guard** (`live_guard.rs`) aborts guarded test builds that resolve per-user paths.
  Explicit-path opens never trip it.

## 4. Dispatch

`dispatch_apply` (`src-tauri/src/dispatch.rs:298`) → `apply` (:325) runs in this order:
1. Take a global tokio `DispatchGate` (:342).
2. Open the backend via `resolve_active`/`open_backend` (:349).
3. `transfer_refusal` checks the `TransferRegistry` (:352).
4. Read `dispatch_gate` from the **herdr engine's views** and `DriveRuntime::send_settling` (:362, :76).
   An unknown worktree gives `NotIdle("offline")`; in Board mode that is **still reserved, not
   refused**.
5. `dispatch_reserve(id, "keitora", wt)` (:391). The dispatcher identity is the literal `"keitora"`.
   `AlreadyDispatched` returns early.
6. Then one of two branches:
   - `Gate::Go` (:407): `UserConfig::load()` (process registry, :416) → `resolve_cli` → render the
     ritual → **`inject_steps` writes lines into the herdr pane via `SharedBackend::write_line`**
     (:439) → `note_dispatch_delivery` → log `dispatched`.
   - Any other gate (:464): `dispatch_log_add(id, wt, "queued", "")`, `queued_reason` (:161)
     `"<wt> busy — reserved"` (or terminated), `dispatched: false`.

The CLI's `dispatch_requests` rows are executed by the same `apply` from the Tauri DB watcher. Nothing
executes them on GPUI.

The **actor/assignee** is a worktree name. Claim, done and unclaim take the UI's selected worktree.
Create, update and release use `current_worktree()`, a basename of the `git rev-parse --show-toplevel`
of the app's cwd, usually `"unknown"` in a bundle. Dispatch uses `"keitora"`.

**Safe real answer.** With no herdr server, Tauri's engine is not ready, so the gate is `NotReady`.
That is exactly the queued branch: a pure DB reserve, a `queued` audit row and "busy — reserved". This
is reachable with zero herdr contact, and it is what the mock does without a server. So the
recommendation is to **serve the DB part (reserve + queue) and never inject.** `Unavailable` should be
answered only when the project's task backend is not `sqlite`, the home isn't a sandbox (see risks), or
the worktree is unknown (a decision is needed here: the mock says `NotFound`, while Tauri Board reserves
anyway).

## 5. Recommended cut for #114 (ADR 0001)

**RealBackend serves** (all worker jobs):
- A `State::task_store(write: bool)` that does `State::load()` → `active_config` (`real.rs:376`). It
  refuses `tasks.backend != "sqlite"` with `Unavailable`.
  - Reads use `open_task_db` (read-only, `real.rs:390`); a missing DB gives an empty board.
  - Writes use `SqliteBackend::open(&db_path)`, sandbox-only.
  - A project with no active config gives `NotFound`.
- Reads:
  - `board_snapshot`: `board_snapshot(&resolve_filter(None, &pc))` stamped with `pc.project.name`. The
    read-only path needs read-only list/reservations; see the core note below.
  - `active_tasks`: `LocalStore::active_tasks()`, read-only.
  - `tasks_revision`: a new read-only `LocalStore::task_revision()` with the same SQL as
    `revision_blocking`.
  - `task_get`: get + deps_tree + logs(50).
- Writes:
  - `task_claim`, `task_done` and `task_unclaim` take the explicit actor.
  - `task_new`, `task_update` and `task_release` use `APP_ACTOR = "keitora"` (= mock `WRITER`). This is
    a recorded departure from Tauri's `current_worktree()`, which is nondeterministic and cwd-coupled.
  - `task_delete`.
  - `dispatch_apply`: `dispatch_reserve(id, "keitora", wt)` then `dispatch_log_add(…"queued","")` →
    `{dispatched:false, reason: queued_reason(wt,false)}`. `AlreadyDispatched` → `ALREADY_DISPATCHED`.

**Core** (`keitora_core::tasks`, #101 pattern: src-tauri calls it, behaviour identical). Move only
what encodes behaviour:
- `resolve_filter`;
- `detail(backend, id)` with the 50-row log cap;
- `release_as(backend, id, actor)` (release + `released` audit row);
- `queue(backend, id, wt, terminated) -> DispatchOutcome` plus `queued_reason`. Tauri's
  `NotIdle|Stale|NotReady` arm (`dispatch.rs:464-475`) calls it.

`apply`, the gate, the inject and the request mode stay in src-tauri (engine/PTY coupled). Add
`LocalStore::task_revision`, `list`/`dispatched_reservations` read-only (or a
`SqliteBackend::open_read_only`) to keitora-tasks, with `#[cfg(test)]` coverage.

**Events:**
1. After every successful write job, call `s.send(Event::TasksChanged)`, matching the mock's
   immediacy. The app's dispatch/release `reload` already covers its own view.
2. Extend `Poller` (`poll.rs:27`). Per DB it should track `(session_rev, task_rev)` and send
   `TasksChanged` when any task rev moved. This catches sandbox-shell `keitora task …` writes.
3. To avoid a duplicate, the write job refreshes the poller's baseline for that DB on the same worker
   (serial, so no race).
4. Do not send `SessionsChanged` on task writes; the rail's `TasksChanged` route re-reads the overview.
   The mock's extra `SessionsChanged` should be tolerated by the contract (assert "≥1 TasksChanged",
   not exact sets).

**World/sandbox:**
- `World` gains `tasks: Vec<WorldTask {key, id, title, status, priority, assigned_to, tags}>` and
  `deps: Vec<(key, task, depends_on)>`. `World::standard()` seeds `proj` with, for example:
  - #1 open;
  - #2 open blocked by #1;
  - #3 active on `alpha`;
  - #4 done;
  - #5 backlog (hidden from the board).
- `scenario()` emits the fixture's `tasks`/`deps`/`last_task_id`.
- `Sandbox::build` seeds via `SqliteBackend::open(task_db(key))`: `create` as `"keitora"`, then
  `add_dep`, `claim` for active, `set_done`, `backlog`. Ids follow insertion order, so create them in
  id order.
- `Subject` gains `write_task: Box<dyn Fn(&str /*key*/, i64 /*id*/, &str /*title*/)>`, an out-of-band
  edit. On the sandbox it is `SqliteBackend::update`; on the mock it is a new
  `MockBackend::edit_task_title` that emits.

**Contract cases** (both adapters, in `backend_contract!`):
1. `board_follows_the_world`: ids, status, assignee and edges equal; backlog hidden; `project` = resolved
   name.
2. `active_tasks_follow_the_world`.
3. `task_get_carries_deps_and_logs` (deps depth/order; `created` is in the logs); unknown id → `None`.
4. `new_task_appears_and_tells` (TasksChanged, revision moves, `created_by == "keitora"`).
5. `update_patches_and_refuses_empty` (`Invalid`).
6. `claim_then_done_unblocks` (`unblocked == [2]`); `claim` of a blocked task → `Invalid`; a re-claim →
   `AlreadyYours`.
7. `unclaim_refuses_a_non_owner`.
8. `release_reopens`; release of a done task → `Invalid`.
9. `delete_refuses_a_depended_on_task`.
10. `dispatch_without_a_server_queues`: on `without_server()`, `dispatched == false`, the reason ends
    "— reserved", it is assigned, there is no reservation, and a re-dispatch is not refused.
11. `dispatch_refuses_blocked_or_assigned_elsewhere`.
12. `an_outside_task_write_tells_tasks_changed` (via `write_task` + `tick`; once, then quiet).
13. Tighten `every_read_resolves`/`every_task_write_resolves` so task calls must now be `Ok`.

Real-only tests:
- A `github`-kind project → `Unavailable` without touching the sidecar.
- On an unsandboxed home, writes → `Unavailable`.
- The poll is panic-free (`PollsClean`).

**Clippy bans to add** (`gpui/backend-real/clippy.toml`):
- `keitora_tasks::open_backend` (github → live sidecar/network);
- `keitora_tasks::current_worktree`, `current_worktree_in`, `git_toplevel` (process cwd);
- `keitora_tasks::config_path` (resolves);
- `keitora_tasks::github::backend::GitHubBackend::open`.

`resolve_active` and `resolve_sidecar_path` are already banned.

**Risks:**
- **Live home.** `--live-home` reads go through the live registry, and writes would hit the user's real
  `tasks.db`. #114 should gate every task write and dispatch on `home.sandbox.is_some()` and answer
  `Unavailable` otherwise, until a sign-off. Live reads stay read-only.
- **Behaviour identity.**
  - The app actor differs from Tauri (`"keitora"` vs `current_worktree()`). Record it in the
    proposal.
  - Board-mode dispatch to an unknown worktree differs: the mock gives `NotFound`, Tauri reserves.
    Pick one and make both adapters agree.
  - Error strings: the mock's `NotFound("task #N")` (`mock.rs:1167`) vs the store's "task #N not
    found". The contract should compare variants, or the mock aligns.
- **Write-path side effects.** `SqliteBackend::open` creates or migrates the DB. That is fine inside
  the sandbox, but it should only happen on writes.
- **Silent row drops** in `map_rows` hide bad tasks. Map strictly or log loudly.
- **Unexecuted dispatch requests.** CLI `keitora task dispatch` from a sandbox shell queues
  `dispatch_requests` that nothing executes on GPUI. That is acceptable, but document it.
- **The `github` backend kind** escapes `referenced_paths` (§3). Refuse it explicitly.
