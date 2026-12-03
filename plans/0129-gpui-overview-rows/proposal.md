# 0129 — live overview rows on the real backend (sandbox)

**Task:** #129. **Branch:** `llm/andrew/keitora/0129-gpui-overview-rows` from `gpui-poc@0b40d43d`.
**Research:** `research/overview-rows.md` (*or §n*).

## What's actually wrong (or §TL;DR)

The real backend already reads every project's task DB on its 2.5 s poll. `SessionsChanged`
already makes the app re-read the overview, which drives background attention. Nothing fires on
`--backend real` for three reasons:

1. **No sandbox server:** every row is stale. That's the `stale_iff_no_server` contract (and
   Tauri's behaviour); stale rows never produce news. That stays.
2. **A sandbox server with managed terminals:**
   - the session overlay forces a lane with a running pane to `idle`, hiding the
     busy/waiting its agent writes (`overlay.rs:88-91`);
   - a lane known but not live reads `offline`.

   So a background session never goes busy → waiting. **This is the bug.**
3. **A project with no task DB** shows no overview rows, while `sessions_list` shows idle rows
   for it.

## Design (or §5, adopted)

1. **A live lane shows its agent's hook state.**
   - Keep the row's `state` and set `agent=present`, `pid=None`, `stale=false`.
   - `idle` only for a live lane with no row.
   - Known-and-not-live stays `offline`.
2. **A launch resets the lane's hook row to `idle`.** This happens in `launch_steps`, through
   a sandbox-guarded writable opener (the same `inside(root, db)` check as `tasks.rs`), and
   resume is covered.
   - It keeps a stale `waiting` from a previous agent from alerting.
   - It makes the agent's next write a real revision change.
3. **The overview applies the overlay when there's no DB,** so it matches `sessions_list` for
   every project.
4. **No new events or polls.** The cost is unchanged: O(projects) per 2.5 s, quiet on
   heartbeat-only writes.
5. **Sandbox only.** Rows are live only while the sandbox's own server runs, because a host
   exists only on a sandbox. No-host rows stay stale.

## Contract and tests

**New contract cases**, on the mock and on real with a fake host:
- `a_background_hook_change_reaches_the_overview`;
- `a_launched_background_lane_shows_its_agent_s_hook_state` (fails on real today);
- `a_relaunch_forgets_the_last_agent_s_prompt`;
- `the_overview_and_sessions_list_agree_on_the_active_project`.

**`real_tests`:** a heartbeat-only hook write sends no `SessionsChanged`, so the poll stays
quiet.

## The guarded sandbox notification run

- **A notification counter:** `notify::post` bumps a process counter
  (`counters::notifications_posted`), readable by the smoke report. There's no other way to
  observe the post outside the test platform.
- **A new `--session-smoke` phase,** run with notifications on for that phase only:
  1. launch a lane in a **non-active** sandbox project;
  2. write `waiting` into that lane's sandbox hook row through the sandbox's own writer, as
     its agent's hook would;
  3. wait for the poll;
  4. assert that the overview row reads Waiting and the notification counter rose by
     exactly one;
  5. clean up.

  The phase is recorded in the report.
- **Guards:** the same as #103 (`e2e.ps1`). The OS toast that appears names the sandbox's
  placeholder project.

## Decisions

- **D1 — Fix the overlay, not the poll** (or §5). It's the root cause.
- **D2 — No-host stays stale.** It's the contract, and Tauri parity.
- **D3 — Reset to `idle` on launch** (matches the mock's launch). A heartbeat mark at bind
  time was rejected: 1 s resolution, and same-state writes don't move the revision.
- **D4 — The counter seam** for the guarded proof. It costs nothing in production (one
  atomic).
- **D5 — Rebase onto #130's quiesce** once it lands, before the final validation.

## Sequencing

1. Backend: overlay, launch reset, the no-DB overview, contract cases and the quiet-poll test.
2. App: the notification counter and the background phase in `--session-smoke`, with tests.
3. Guarded sandbox run (quiet window), rebase onto #130, validation.

## Refine cycle 1: binding revisions

The findings in `research/refine-1.md` (2 blockers, 5 majors, minors) are binding as written there
and replace the sections above where the two disagree. All of them were checked against the code.

- **B1 + B2: launch resets the row to `offline`, before the pane exists.**
  - The reset happens in `launch_steps` after `close()` and before `host.create()`. If the write
    fails, the launch fails and no pane is created.
  - Overlay for a live lane:
    - hook says `offline`, or there is no row: `idle` with `agent=Starting`, which the latch reads
      as offline;
    - any other state passes through with `agent=Present`.
  - So a launch neither latches a "finished" from an old `busy` nor swallows the new agent's first
    `waiting`.
  - The mock's launch sets `Starting` to match.
- **M1: the overlay is added only when the DB file is missing.** This is a new default method on
  `SessionSource`, called from `project_overview`. A locked or unreadable DB keeps its empty
  list.
- **M2: the smoke waits before writing `waiting`.** It waits until the store's overview shows the
  launched lane, then writes.
- **M3: `set_os_notifications` is compiled for tests and under `feature = "perf"`.**
- **M4: a recorder replaces the counter.** `notify::post` records `(tag, title, background)` under
  `feature = "perf"`. The smoke asserts that the sandbox lane's tag was posted with
  `background == true`. The report says the app posted it; it can't show the OS displayed it.
- **M5: `quiesce` also drains the session worker** with a no-op job. This is done during the
  rebase onto #130 (`5b3fea4d`), once that lands.
- **Minors, applied as written:**
  - run the `inside()` check before `LocalStore::open`;
  - keep the row's task pointer on reset;
  - check that the smoke's writer and the backend's reader resolve the same DB file;
  - note the mock/real difference on a hook write after terminate;
  - dismiss the smoke's toast in cleanup;
  - take the quiet-poll test's baseline after the DB exists.

## Refine cycle 2: binding revisions

`research/refine-2.md` found 0 blockers, 3 majors and 9 minors. The design does not change
materially, so refinement ends here. These are binding as written there:

- **The mock promotes `Starting` to `Present`** whenever its ticker, dispatch prompt or
  `set_session` moves a lane's state. Recovery resume sets `Starting`.
- **The missing-DB overlay gets its own tests,** because a launch now creates the DB, so no
  contract case can reach the missing-DB path.
  - a `keitora-core` unit test;
  - a real-backend test that deletes the DB after a launch.

  The check uses `try_exists()`.
- **The smoke's background phase has its own cleanup step, which runs before stop-all even when
  the phase fails.** The cleanup turns notifications off and dismisses the toast. The wait is
  ≤ 10 s, and the phase asserts there was no earlier record with the same tag.
- **The minors are applied as written.**
