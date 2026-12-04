# 0210 — GPUI live dispatch serving: consult the status.db writer gate

## Problem

On real projects with the permission to change tasks, the preview serves `keitora dispatch`
requests (`tasks::serve_dispatch_requests`) for lanes whose preview pane runs an agent. It
never looks at the user's `status.db`. While the desktop app runs, both can claim the same
project's dispatch rows: the compare-and-set keeps a row from running twice, but which one
types it is a race, and the preview may type into a lane the app thinks it owns.

Live drive serving (#199) already stays shut while a Keitora app holds `status.db`
(`Home::live_drive_open`, built on `keitora_tasks::no_live_writer`, which fails closed).

## Change

- `real.rs`: one private `Home::no_app_running()` (the user's `status.db` path is known and
  `no_live_writer` says nobody live holds it). `live_drive_open()` uses it; a new
  `live_dispatch_open()` is `live_tasks().is_some() && no_app_running()`.
- `tasks.rs`:
  - `serve_dispatch_requests` returns at once off a sandbox unless `live_dispatch_open()`.
  - `serve_project_requests` re-reads the gate before each `dispatch_request_begin` on real
    projects (as drive does before each claim), so an app that starts mid-pass takes the rest.
- The board's own writes and its dispatch button keep their current gate (the permission
  to change tasks). The request queue is the shared surface; the board is the user acting.
- Docs: the `serve_dispatch_requests` comment and `gpui/packaging/README.md`'s live-tasks
  paragraph say requests wait while the app runs.

## Tests (first)

- `tasks_tests`: the live `rig` gets a temp `status.db` path (missing: no app), so the existing
  serving tests keep passing through the gate.
- New: with an app holding `status.db`, a filed request for the preview's agent lane stays
  `pending` as filed, nothing is typed, nothing reserved.
- New: a `status.db` the gate can't read (garbage bytes) also leaves it pending (fails closed).
- New (`real.rs` unit): `live_dispatch_open` needs both the permission and an open gate; no
  `status.db` path at all keeps it shut.
- The gated live dispatch smoke already passes a missing `status.db`.

## Out of scope

- Gating the board's own task writes on `status.db`.
- The desktop app adopting preview deliveries (#208).

## Refine

A sonnet fact-check found every claim about the code true. Only the `tasks_tests` live `rig` needs a
`status.db` path, and no other test home serves live dispatch requests. An opus adversarial review
then bound these changes:

- **Begun rows finish.** The gate is read before each `dispatch_request_begin`, never between
  begin and delivery. A row the preview began always runs to `applied` or `refused`, because
  nothing recovers a row stuck in `running`.
- **A shut gate ends the pass.** It does not skip row by row, which matches drive. The window
  between the check and the begin is accepted: the begin's compare-and-set still keeps a row from
  running twice.
- **The gate comes first.** While the app runs, a tick then costs one read-only `status.db` open
  and no task-db reads.
- **Comments.** Those that call request serving "the same gate as the board's writes" are
  corrected (`tasks.rs`, `poll.rs`). Board dispatch keeps the permission alone: that is the user
  acting.
- **README.** Requests wait while the app runs, and the app takes or expires them. A `status.db`
  from another build keeps them waiting too.
- **Tests added.** A stale writer (an app that exited) reopens the gate. Garbage bytes keep it
  shut.
- **Tests not added.**
  - *Mid-pass app start:* needs a hook between rows, and drive's equivalent isn't tested either.
  - *Sandbox ignores `status.db`:* a sandbox home has no `status.db` path.

## Quality pass

- **`/code-review high`:** five nits.
  - Fixed: the gate is read again before a project's task DB is opened writable, so a shut gate
    ends the whole pass, not only one project. The stale-writer test backdates by
    `STATUS_FRESH_MS`, the constant the gate actually checks.
  - Left:
    - a starved app heartbeat reopening the gate after 15 s (the same rule as drive, shared in
      `no_live_writer`);
    - no log line for a gate shut by an unreadable or other-schema file (the README says so);
    - the per-row read cost (paid only for rows the preview would take).
- **`/simplify`:**
  - Fixed:
    - one `shut` closure for the per-project and per-row reads;
    - the read before the writable open covers the first begin;
    - one `status_path` for both live rigs;
    - one `agent_lane_with_request` setup for the three new tests;
    - `left_as_filed` points at its drive counterpart.
  - Skipped:
    - dropping the entry check (it would trade one `status.db` read per tick for every
      project's task-DB scan);
    - time-throttled re-reads (would loosen the design);
    - `no_live_writer`'s double stat (outside this diff);
    - moving the gate into `writable_request_stores` (would hide "closed" behind `Ok`).

## Validation

Rebased onto gpui-poc 56443660 (#214). Every step ran after a minute clear of UBT, cl.exe and
link.exe.

- **Build and lint:** every commit builds; fmt and three clippy runs are clean.
- **Tests:** the bins with perf and screenshot, and `yarn test`, are green.
- **Cross-checks:** the macOS and Linux cross-checks with clippy are green.
- **Real-server tests:** the gated tests are green on the `ff4c425` sidecar (the live dispatch
  and drive smokes, the sandbox drive and dispatch smokes, and the fake's own).
- **`cargo test --workspace`:** green except one load-sensitive backend test per full run, each
  passing alone and none touched by this change:
  - `an_ordinary_fresh_launch_waits_no_window` (a wall-clock bound);
  - `a_running_lane_whose_task_db_is_gone_still_shows_in_the_overview` and
    `a_missing_db_is_refused_and_never_created` (a Windows delete of a DB still open
    elsewhere).

  The next full backend lib run was green (551). The three tests are filed as #220.
- **Drive-send claims check:** the flaky claims check in the drive-send test is left to #184,
  which fixes it.
