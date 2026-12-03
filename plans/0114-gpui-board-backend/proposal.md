# 0114 — the board's tasks on the real backend

Task #114, lane B. It covers the P4 slice "board" in `plans/gpui-poc-completion.md`, plus
P5, P6 and ADR 0001. The dependency map, with citations, is in `research/board.md`. This
builds on:

- #113: `State::load()`, read-only task DBs, the session poller, contract `Subject`;
- #115: `ActivityEngine`, the pattern of serving surfaces without a server;
- #122: explicit paths and the live-path guard.

## Goal

On `--backend real --sandbox`, the board works:

- listing tasks and showing the columns;
- creating, editing and deleting tasks (this serves the Inspector and TaskForm);
- the task detail: its dependencies and activity log;
- claim, done, unclaim and release;
- dispatch.

It all runs against the sandbox's own task DB, through explicit paths, and the board updates
live. Dispatch never reaches a herdr server or the live app. Without a server it reserves and
queues, as the desktop app does. The contract suite covers every task call on both adapters.

## Scope

**In**

1. **RealBackend task calls**, all as worker jobs, directly on keitora-tasks. One internal
   `State::task_store(write)` resolves the active project from `State::load()`:
   - It refuses a project whose `tasks.backend` isn't `sqlite` with `Unavailable`. The
     `github` kind reaches a sidecar under the config home and the network.
   - Reads open the DB read-only; a missing DB reads as an empty board.
   - Writes open it with `SqliteBackend::open(<explicit path>)`, and only on a sandbox home:
     on `--live-home`, every write and dispatch answers `Unavailable` until the human signs off.
   - With no active project, the answer is `NotFound`.

   The calls:
   - `board_snapshot`, `active_tasks`, `tasks_revision`, `task_get` (the task, its
     dependency tree, and the last 50 log rows);
   - `task_new`, `task_update`, `task_claim`, `task_done`, `task_unclaim`, `task_release`,
     `task_delete`;
   - `dispatch_apply`: reserve, then log the task as queued. It answers "not dispatched:
     `<worktree>` busy — reserved", Tauri's own answer when there is no server. It never types
     into a pane.
2. **To keitora-tasks:**
   - a read-only `LocalStore::task_revision()` (the same SQL as the desktop app's revision);
   - read-only forms of the list and reservation reads the board snapshot needs.

   Each comes with tests.
3. **To keitora-core** (`keitora_core::tasks`, following #101's pattern; src-tauri calls it and
   keeps the same behaviour). Only the logic that encodes behaviour moves:
   - `resolve_filter` (the board's status filter);
   - `detail(backend, id)` (the 50-row log cap);
   - `release_as(backend, id, actor)` (release plus its `released` audit row);
   - `queue(backend, id, worktree, …) -> DispatchOutcome` and `queued_reason`.

   The dispatch gate, inject and request mode stay in src-tauri: they are coupled to the
   engine and the PTY.
4. **Events:**
   - Every successful write sends `TasksChanged`.
   - The session poller also tracks each DB's task revision. A tick in which one moved sends
     `TasksChanged`, which catches `keitora task …` run from a sandbox shell.
   - A write job refreshes that DB's baseline, so its own write is not announced twice.
5. **World, sandbox and mock:**
   - `World` gains seeded tasks and dependencies. In `proj`: #1 open; #2 open and blocked by
     #1; #3 active on `alpha`; #4 done; #5 in the backlog (hidden from the board).
   - The sandbox writes them in id order, as the app actor would. The mock gets them through
     the world's scenario.
   - `Subject` gains `write_task`: an edit made outside the backend.
6. **Contract** (both adapters):
   - `board_follows_the_world`, `active_tasks_follow_the_world`,
     `task_get_carries_deps_and_logs`;
   - `new_task_appears_and_tells`, `update_patches_and_refuses_empty`,
     `claim_then_done_unblocks`, `unclaim_refuses_a_non_owner`, `release_reopens`,
     `delete_refuses_a_depended_on_task`;
   - `dispatch_without_a_server_queues`, `dispatch_refuses_blocked_or_assigned_elsewhere`;
   - `an_outside_task_write_tells_tasks_changed`;
   - the task calls in `every_read_resolves` become `Ok`.

   Real-only tests: the `github` kind is refused without touching a sidecar; writes on an
   unsandboxed home are refused; the poll is panic-free.
7. **Clippy bans** (backend-real): `keitora_tasks::open_backend`, `current_worktree`,
   `current_worktree_in`, `git_toplevel`, `config_path`, and `GitHubBackend::open`.

**Out**

- Adding or removing dependencies: neither the trait nor the desktop app has it.
- Dispatch that types into a session. That needs a running server, so it waits for #126
  (managed keitora-herdr) and #103. `dispatch_requests` queued from a sandbox shell are not
  executed on GPUI.
- The board's UI: the board, the Inspector and TaskForm are already there (#93).

## Decisions (proposed)

1. **The app actor.** Writes record the actor `"keitora"`, the same as the mock's writer.
   Tauri records `current_worktree()`, the git top level of the process's working directory,
   which is nondeterministic and tied to the cwd. Recorded as a departure (P5 favours a
   deterministic contract).
2. **Dispatch to a worktree the project doesn't configure** is refused with `NotFound` on
   both adapters (the mock's rule). Tauri reserves instead. Recorded as a departure; the board
   only offers configured lanes.
3. **No writes off a sandbox.** Every task write and dispatch on `--live-home` answers
   `Unavailable`; reads stay read-only (P6: the human's task board must be untouched).
4. **Error comparisons.** The contract compares error variants, not their strings.
5. **Rows that don't map.** A task row that fails to map is logged loudly and fails the read,
   rather than vanishing from the board.

## Risks

- `SqliteBackend::open` creates or migrates a DB; it runs only on writes, and only on a
  sandbox.
- Behaviour identity in src-tauri for the moved helpers: the move is mechanical, with tests.
- Double events (a write plus the poll): handled by the baseline refresh above.

## Complexity

Large. Sequenced stage files.

## Refine cycle 1 — binding revisions (supersede the sections above where they conflict)

A read-only fact-check and adversarial review (22 findings) found the safety design sound,
with one window to close. Every finding is folded in below.

**Facts corrected**
- **`every_task_write_resolves`** (`contract.rs:525`) accepts only `Unavailable` or
  `NotFound`. With seeded tasks it is rewritten, not just loosened.
- **The no-server dispatch reason** is exactly `"<wt> busy — reserved"`. There is no "not
  dispatched:" prefix; the board builds its own toast. The real backend always passes
  `terminated = false`, because the terminated keys need a herdr client.
- **The GitHub backend can't be named for a ban.** `github` is a private module, so a clippy
  ban on `GitHubBackend::open` names nothing; `open_backend` is its only route, and that is
  banned. `current_worktree_in` runs git in an explicit dir, and is banned with that reason.
- **Line numbers:** `open_task_db` is at `real.rs:394`, `active_config` at `real.rs:377`.

**Binding design**
1. **No `keitora_core::tasks` module.** The helpers are 7–10 lines each, and moving `queue`
   would drag Tauri's `DispatchOutcome` with it (ADR 0001; P4 "tasks are already a crate").
   - The pure pieces go in `keitora_tasks::dispatch`: `queued_reason`,
     `TASK_DETAIL_LOG_LIMIT = 50`, `ListFilter::board(archive_days)`, and the unknown-worktree
     rule. src-tauri calls them, with identical behaviour.
   - The real backend writes release, detail and queue as plain calls; its GPUI choices
     (actor, refusals) differ on purpose.
2. **Reads go through `SqliteBackend::open_read_only(path)`.** It is read-only: no
   `create_dir_all`, no pragma writes, no `init_schema`. Every `TaskBackend` read then works
   unchanged, including `board_snapshot`, `get`, `deps_tree`, `logs` and `revision`.
   - `LocalStore::task_revision` shares one `pub(crate)` SQL function with
     `revision_blocking`.
   - Cycle 2 checks that this is feasible, including the async runtime.
3. **The write gate is checked at the open.** `task_store(write = true)` resolves the config
   once and checks `inside(sandbox_root, db_path)` right before `SqliteBackend::open`. A shell
   edit to `keitora.toml` between the load and the write can't redirect a write.
   - `SqliteBackend::open` and `LocalStore::open` are banned in backend-real, allowed only in
     `task_store` and the sandbox's seeding.
   - Every write and dispatch goes through `task_store(true)`; on a non-sandbox home it
     answers `Unavailable`.
4. **Events come from the poller, not by hand.** After every successful write, the job runs
   `poller.run_once(s)` on the worker. The poller tracks each DB's
   `(session_revision, task_revision)` and sends `SessionsChanged` and `TasksChanged`
   separately, when its half moved. No duplicate follows, and a claim that changes a lane's
   current task still tells the rail.
5. **No active project:** board reads answer `Ok(empty)`, as the mock does; writes answer
   `NotFound`. A `with_active(None)` contract case covers it.
6. **The world stays unseeded.** `World::standard()` (53 uses) is not seeded. A
   `with_tasks()` builder adds:
   - in `proj`: #1 open; #2 open, blocked by #1; #3 active on `alpha`; #4 done (claimed and
     finished by `bravo`); #5 backlog;
   - one dispatched reservation (#6 open, reserved for `charlie`, logged `dispatched`);
   - the log rows the seeding writes;
   - an active task's session row carries its `current_task_id`, as a hook would write it.

   `World::scenario()` emits tasks, deps, `last_task_id`, logs and reservations.
7. **Mock parity.** The mock's board drops the backlog (and the archive) and sorts by
   `(priority rank, id)`. Every other mismatch found in cycle 2 is fixed in the mock, unless
   the mock is the documented behaviour.
8. **Contract.**
   - The cases from item 6 of the scope, plus:
     - `ALREADY_DISPATCHED` on the seeded reservation;
     - a reservation appears on the board;
     - a done task claimed by its owner (pinned to the shared behaviour: it reactivates);
     - `task_done` by a non-owner is `Invalid`;
     - dispatch to an unknown worktree is `NotFound`; with an empty configured list any
       worktree is accepted, as in Tauri;
     - `task_get` of an unknown id is `None`;
     - `with_active(None)`.
   - Every dispatch case runs on `without_server()`.
   - Events are asserted as "at least one `TasksChanged`". The revision is asserted only to
     change. Logs are checked for presence, not order. Errors are compared by variant.
   - `Subject` gains `set_task_title`; the real `tick` stays the poll.
9. **Rows that don't map:** a strict `map_rows_strict` fails the read; the rail keeps the
   lenient one.

**Decisions, revised**
1. **The app actor `"keitora"`.** This matches what Tauri intends: `tasks.rs:320` says the
   app acts as `keitora`, and dispatch uses that literal. It is not a departure; only Tauri's
   create and update still record the cwd's worktree.
2. **Dispatch to a worktree the project doesn't configure** follows Tauri's rule: refused
   (`NotFound`) when the configured list is non-empty and lacks the name. The shared function
   lives in `keitora_tasks::dispatch`.
3. No writes off a sandbox (P6).
4. Errors are compared by variant.

## Refine cycle 2 — verification (binding)

A focused read-only review of the revised design.

**Read-only reads (feasible).**
- Every board read (`get`, `list`, `blocked_by`, `blocks`, `deps_tree`, `logs`,
  `revision_blocking`, `dispatched_reservations`, `active_tasks`) is a plain SELECT. None
  relies on `open_conn`'s pragmas.
- `open_read_only` sets its own busy timeout, as `open_ro` does, and checks `exists()` first:
  a missing DB is an empty board.
- `TaskBackend` is async-trait wrappers over `*_blocking` methods, with no tokio runtime
  needed. The worker uses `futures::executor::block_on` or the blocking methods directly.
- An old DB never opened by current code may lack `dispatch_log`; reads then fail loudly.
  That is an accepted, low risk.

**Events (verified).**
- Every real write moves the task revision `MAX(task_log.id):COUNT:MAX(dispatch_log.id)`:
  create, update, claim, done, unclaim, release, delete and dispatch.
- Done on a task already done, `AlreadyDispatched`, and an empty update write nothing and
  tell nothing; the contract expects no event for them.
- The poller keeps each half's last value separately when its read fails.

**Mock-parity fixes.** All are in the mock; the rest matched.
- **Board:** drop the backlog and the archive (on the mock's clock), and sort by
  `(priority rank, id)`.
- **No active project:**
  - board reads answer `Ok(empty)` and writes `NotFound`, separately from the cold-load
    `Unavailable` (the cycle-1 note "as the mock does" was wrong);
  - the real backend answers the same.
- **An empty configured worktree list** accepts any worktree, through the shared
  `keitora_tasks::dispatch` rule.
- **Without a server** the dispatch reason is always the "busy — reserved" text, and the world
  holds no terminated lanes.
- **The contract compares as sets:** `blocked_by`, `unblocked` and the log rows (seeded rows
  share one second).

## Sequencing

See `000-prompt.md`.

## Implementation notes

- **Screenshots** (`--backend real --sandbox <scratch> --view board`, dark and light),
  checked by eye:
  - Open shows #1 (Claim) and #2 "blocked by #1";
  - #6 "sent ✓" on `proj`, #3 on `alpha`; the rail's `alpha` lane shows #3;
  - the done task sits behind "show done".
- **The default sandbox** (`gpui-sandbox`, `scripts/gpui-sandbox.ps1`) now holds the
  contract world's tasks.
- **Mock board order** is left as inserted. The app ranks cards itself, the contract compares
  the board as a set, and sorting broke 8 app tests that pin card order.

## Quality pass — outcomes

`/code-review high` (1 important, 4 nits) and `/simplify` (13 items) ran.

**Fixed**
- A dispatch that reserved answers queued even if its audit row fails, as the desktop app
  does ("never-Err-after-reserve").
- A release logs `released` under the lane the task was held on; a contract case pins that
  releasing a sent task clears its sent mark.
- The rail is polled after a write that failed partway.
- One `APP_ACTOR`.
- Moved docs are back on `work_number`; the src-tauri `use` lines no longer carry stale docs.
- `map()` goes through `map_one`.
- `Store` is split into `read_store` and `writable_store`, so the unopened path is gone.
- The revision and active tasks read through `ReadStores`.
- The sandbox opens its task DB in one place.
- The real backend's module doc and the `DRIVING` doc are fixed.
- The contract's `use` is at the top.

**Skipped (with reason)**
- Calling `*_blocking` instead of `block_on`: most of them are `pub(crate)` in keitora-tasks,
  and `block_on` over an inline future costs nothing measurable.
- Ticking only the written DB after a write: the full tick is a handful of read-only queries
  at sandbox scale, and it keeps one code path.
- Sharing one `Sandbox` through an `Arc` in the test subjects: a test-only nicety.
- Folding the `TasksChanged` counters: a test-only nicety.
- The poll reading through `ReadStores`: it was already per-tick before this task; noted as a
  follow-up for P8.
