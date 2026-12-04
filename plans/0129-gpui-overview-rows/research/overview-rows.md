# Research: live overview rows for background attention on `--backend real`

Read-only map of `gpui-poc` at `0b40d43d` (branch `llm/andrew/keitora/0129-gpui-overview-rows`).
Paths are repo-relative; `file:line` refers to this tree.

## TL;DR

- **The premise needs correcting.** The real backend does not treat non-active projects
  differently. `projects_overview` and `sessions_list` read through the same
  `State::session_source` (`gpui/backend-real/src/real.rs:197-202`). The poll already reads
  **every** registered project's task DB (`poll.rs:47-60` via `State::task_dbs`,
  `real.rs:247-255`). Every `SessionsChanged` already re-reads the overview
  (`gpui/app/src/store.rs:272`). That plumbing is tested:
  `a_project_s_first_hook_row_tells_sessions_changed` (`real_tests.rs:170-188`).
- **Why no background notification ever fires on real:**
  1. **No host** (`--backend real` without `--terminals managed`, or live data): the rows
     are `HookRows` (`crates/keitora-core/src/projects/sessions.rs:70-84`), and every row in
     every project is `stale: true`. A stale row never steps a latch
     (`gpui/model/src/attention.rs:324-329`), so there is never news, active or background.
     This is deliberate: the contract requires `stale_iff_no_server` (`contract.rs:232-244`),
     and 0124's D8/V7 records it (`plans/0124-gpui-bg-notify/proposal.md:80-84,158-165`).
  2. **With a host** (sandbox + `--terminals managed`): rows are confirmed (`stale=false`),
     but `SessionOverlay::apply` forces **every lane with a running pane to `idle`**
     (`sessions/overlay.rs:88-91`, `running()` at `:127-131`). It also forces every lane
     launched before and now pane-less to `offline` (`:92-95`). The hook state that an agent
     inside the pane writes (`busy`/`waiting`) is overwritten, so the latch never sees
     busy→waiting on a real session. Only lanes this backend never launched pass hook
     state through live.
  3. **Smaller asymmetry.** When a project has no task DB yet, `project_overview` gives no
     rows (`crates/keitora-core/src/projects/overview.rs:58-63`: `open_read_only` fails, so
     `unwrap_or_default`). It never calls `overlay.apply`. `sessions_list` does apply the
     overlay to an empty list (`real.rs:212-215`). So a background project whose panes run
     but no hook has written its DB shows no rows in the overview, while the same project
     shows idle rows when it is active.
- **The minimal fix (sandbox only, by construction).** A host exists only on a sandbox
  (`real.rs:536-539`), so changes inside the overlay or the session launch path are
  sandbox-only for free:
  - a live lane shows its hook state, not a hard-coded `idle`;
  - a launch resets the lane's hook row to `idle` in the sandbox DB;
  - the overview applies the overlay even when a project has no DB.

  No new events and no new poll are needed.

## 1. Where the real rows come from

| Read | Path | Rows |
|---|---|---|
| `projects_overview` | `real.rs:732-742` → `projects::project_overviews(&*s.session_source(&user), &user)` → `overview.rs:33-45,52-82` per project | `SessionSource::sessions(local, resolved, pc)` on a read-only `LocalStore`; a missing or locked DB gives no rows |
| `sessions_list` | `real.rs:829-836` → `State::session_rows` (`real.rs:205-217`) | active project only; no host → `hook_sessions` (`real.rs:462-470`, stale); host → `overlay.sessions` or `overlay.apply(.., vec![])` with no DB |
| `worktrees` | `real.rs:744-756` | `worktrees_in_with(&*source, ..)` (terminated flags from the overlay) |
| source | `real.rs:197-202` | `Some(sessions)` → `se.overlay(user)` (`sessions/mod.rs:227-229`, rebuilt every read); `None` → `HookRows` |

How rows get marked stale:

- `HookRows` → `reconciled_sessions_in(local, None, ..)` (`sessions.rs:29-63`). With
  `views=None`, `overlay_sessions` marks rows stale.
- The overlay with `connected=false` returns rows unchanged, so they stay stale
  (`overlay.rs:81-83`).
- The overlay with `connected=true` (`sessions/mod.rs:120-125`, server status `running`) sets
  `stale=false` on every row of **every** project. The `live` and `known` sets are keyed by
  resolved name across all registered projects (`overlay.rs:46-67`, `map.all()` plus every
  flag entry).

What `apply` does to each row (`overlay.rs:75-121`):

- a live pane → `idle`, `agent=present`, `pid=None`;
- launched before, no pane now → `offline`, `agent=absent`;
- anything else → the hook state, confirmed;
- a running pane with no row adds an `idle` row, scoped to the configured worktrees.

### Events

- **Poll.** `Poller::run_once` (`poll.rs:115-130`) sends `SessionsChanged` or `TasksChanged`
  when any project's `session_revision` or `task_revision` moved, or when the set of DBs
  changed (`poll.rs:69-79`).
  - `session_revision` (`crates/keitora-tasks/src/local_store.rs:380-394`) concatenates
    `worktree=state:rid` plus drive facts.
  - **Heartbeat-only writes don't move it.** The poll stays quiet on hook heartbeats and
    fires only on state, task or drive changes.
- **Session actions** send their own events:
  - launch: `SessionsChanged` and `WorktreesChanged` (`sessions/mod.rs:463-464`);
  - terminate: `:488-489`;
  - stop-all: `:508`;
  - shutdown and restart: `:525`, `:537`;
  - server exit: `:199-200`.
- **The core emit sink** maps `registry::SESSIONS_CHANGED` to `Event::SessionsChanged`
  (`real.rs:324`).
- **App routing** (`gpui/app/src/store.rs:254-285`):
  - `SessionsChanged` → `Read::Sessions`, `Read::Hints`, `Read::Overview`;
  - `WorktreesChanged` → `Worktrees`, `Overview`;
  - `TasksChanged` → `ActiveTasks`, `Overview`;
  - `ProjectChanged` → all five.
  - `Update::Overview` bumps `overview_gen` only when the value changed
    (`store.rs:1375-1378`).

## 2. How the app turns overview rows into background attention and notifications

- **Turned on.** `FocusShell` calls `rail.set_background_tracking(opts.os_notifications)`
  (`focus/mod.rs:442`) and `set_os_notifications` (`:571-574`).
  - `os_notifications = features.os_notifications && opts.backend == BackendChoice::Real`
    (`main.rs:586-587`).
  - `features.os_notifications` is true only for a persisting, non-rail run
    (`shell/mod.rs:119-133`).
  - **`--session-smoke` does not persist** (`cli.rs:616-626`), so a smoke run has
    background tracking **off** unless the smoke turns it on.
- **Store.**
  - Each rebuild runs `hand_over_attention` → `derive_attention` → `derive_background`
    (`store.rs:1909-1912`).
  - `derive_background` (`store.rs:942-998`) runs once per (`overview_gen`, active)
    (`:950-953`). For each overview entry whose `resolved_name` is not the active one,
    deduped by resolved name (`:959-962`), it steps one `BgLatch` keyed by resolved name.
  - It holds a handed-over latch until a fresher overview arrives (`hold_until`, `:977`).
  - It pushes `AttentionNews { background: true }`, whose body comes from `news_body`
    (escalation, then task title, then `needs attention`; `store.rs:719-735`).
  - Latches of projects that left the overview are pruned (`:997`).
  - The active project uses `self.latch` over `snap.sessions` (`derive_attention`,
    `store.rs:844-898`).
- **Latch rules** (`AttentionLatch::update`, `attention.rs:270-358`). The fields that drive
  it are `state`, `stale`, `agent` (via `latch_state`: `Starting` reads busy, `:52-57`),
  `driven_by`, `brokered`, `escalated_reason` (`drive_facts` and `escalation_body`).
  - **Silent seed:** the first non-empty look emits no news (`:285-305`). A new worktree is
    a baseline (`:311-321`).
  - **Stale row:** keeps the previous kind and never steps (`:324-329`).
  - **News** needs `!before && now && !focused && !acknowledged` (`:346-348`).
    `needs_input` (`:79-86`) is `Waiting`, or `Idle` after a turn (busy/waiting→idle,
    `latch_idle_from_turn` `:41-48`). Background latches pass `viewing=None`.
  - **Reset:** no sessions, or a project change, resets the latch, so the next look seeds
    silently (`:281-284`). Per 0124 V6 there is no locked-DB skip.
- **Delivery.**
  - `RailView::emit_attention` (`rail.rs:608-628`) emits `RailEvent::Attention`.
  - `FocusShell::attention` (`focus/mod.rs:743-760`) routes each item with `news_route` and
    either calls `notify::post` (`shell/notify.rs:15-22`, `cx.show_system_notification`
    with tag `notification_tag(key, wt)`; a later post with the same tag replaces it) or
    shows an in-app toast.
- **Cadence.** News arrives once per changed overview. On real, that is one `SessionsChanged`
  per 2.5 s poll tick (`poll.rs:22`), plus one per session action.
- **Dedupe:**
  - the latch emits one item per transition;
  - the OS tag replaces repeats for the same `(key, wt)`;
  - twin registry keys share one latch (0124 V1).

## 3. Mock vs real

- **Mock.**
  - `projects_overview` clones each project's `sessions` (`gpui/backend/src/mock.rs:3500-3513`).
    Mock rows are never stale: the world seeds `stale: false`
    (`scenario.rs:581`, asserted at `world.rs:403-407`), and a launch sets `stale=false`
    (`mock.rs:1213`).
  - `set_session` (`mock.rs:3014-3042`) writes any project's row and pushes
    `SessionsChanged` immediately.
  - A mock launch sets `Idle`, `pid` and `agent=present` (`mock.rs:1209-1213`). A later
    `set_session` then **overrides** that state (`row.state = state`). The mock therefore
    already models "a live lane shows what its agent's hook wrote".
- **Existing contract cases** (`gpui/backend/src/contract.rs`):
  - `overview_follows_the_world` (`:185-214`): keys, names and worktrees only.
  - `sessions_follow_the_world` (`:217-230`): states only, never stale.
  - `stale_iff_no_server` (`:233-244`): every row from `sessions_list` and the overview has
    `stale == !connected`.
  - `a_hook_change_tells_sessions_changed` (`:494-519`): **active** project `proj/alpha` →
    one `SessionsChanged` per tick, and `sessions_list` reads `Waiting`.
  - `launch_terminate_restart_follow_the_mock` (`:356-416`): a launched lane reads `Idle`.
  - The macro is at `:1170+`.
  - The real subject is `real_tests.rs:13-56`. `world.server` gives it a `FakeHost`, and it
    hooks through `Sandbox::write_hook` (`sandbox.rs:336-352`) with
    `tick = poll_sessions_once`. A second, no-host subject is `tests/live_canary.rs:93-117`.
- **Why the mock passes and real doesn't, for background projects:**
  - No contract case writes a hook for a **background** lane, or for a lane **with a pane**,
    and then reads the overview.
  - `sessions_follow_the_world` passes on real because `FakeHost` boots with no panes, so
    every hook row passes through.
  - On real, a hook write to a launched lane is overwritten by `idle`, or by `offline` after
    terminate. The mock keeps it.
  - The no-DB asymmetry is also uncovered: `an_active_project_no_hook_has_written_has_no_sessions`
    (`real_tests.rs:232-235`) launches nothing.

## 4. The session poller

- **What it reads.** Every registered project's task DB, each tick (`State::task_dbs`,
  `real.rs:247-255`). Per tick:
  - one registry load and sandbox filter (`real.rs:224-242`);
  - `effective_config` per project, which reads that repo's `keitora.toml`;
  - per DB: `open_read_only`, then two small aggregate queries (`poll.rs:89-96`).

  Cost is O(projects), with no file watchers.
- **Period and threads.** `PERIOD` = 2500 ms (`poll.rs:22`). A timer thread queues ticks on
  the backend's single worker (`poll.rs:140-166`, `real.rs:560-572`), so reads never race
  each other. A baseline tick is queued before any read (`real.rs:561-563`), and the first
  tick only sets the baseline (`poll.rs:69-70`). Panics are caught and counted
  (`poll.rs:115-130`); `PollsClean` asserts zero at the end of a test
  (`real_tests.rs:59-71`).
- **Tests.** `poll_sessions_once` (`real.rs:614-623`) is the manual tick. The timer still
  runs at 2.5 s in every test backend.
- **Quiesce (#130).** Lives on branch `llm/andrew/keitora/0130-flaky-workspace-test`, not
  merged here; commits `0cd90a39`, `e5b49221`, `5b3fea4d`. It adds:
  - `Poller::quiet: AtomicBool`, checked at the top of `run_once`, and `#[cfg(test)]
    Poller::quiet()`;
  - `#[cfg(test)] RealBackend::quiesce()`: it stops the timer, joins it, drains the worker
    and the settings worker, and is called from `Drop` unless the thread is panicking;
  - a `SandboxDir` test fixture that quiesces before the temp dir goes.

  The cause it fixes: a late tick read a half-deleted sandbox, `effective_config` fell back
  to a scaffold DB under the live home, and the live-path guard aborted the test binary.

  **Implication here:** don't add another periodic reader or thread. Any new reads must
  ride the existing tick or the existing worker so `quiesce` covers them, and new tests
  should use the `SandboxDir` fixture once #130 lands (rebase onto it first).

## 5. Recommended minimal design

### Backend (`gpui/backend-real`), sandbox-only because a host exists only on a sandbox

1. **A live lane shows its agent's hook state** (`sessions/overlay.rs`).
   - For a lane in `live`, keep the row's hook `state` (busy, waiting, idle) and set
     `agent=present`, `pid=None`, `stale=false`.
   - Keep `running()` (idle) only for a lane with **no** row, the added-row branch at
     `:103-119`.
   - Keep `known`-and-not-live as `offline`; nothing runs, so a waiting row from a dead pane
     must not alert.
   - Update the module doc (`overlay.rs:1-6`) and `real.rs:1-12`.
2. **A launch resets the lane's hook row to `idle`** in `launch_steps`
   (`sessions/mod.rs:429-466`), after `map.bind` and before the events.
   - Without this, a row left `waiting` by a previous agent would read `waiting` on a fresh
     pane. The fake sandbox agent never writes hooks.
   - It also makes the next agent write of `waiting` a real revision change, so the poll
     fires. A write that only matched an older stale row would not.
   - Write through a sandbox-guarded opener, using the same `inside(root, db)` check as
     `tasks.rs:86-105`, then `session_upsert(wt, "idle", None, None)`.
   - Resume goes through `launch_target`, so it is covered too.
   - This matches the mock launch, which sets `Idle` (`mock.rs:1209`).
   - Rejected alternative: record a heartbeat mark at bind time and compare
     `last_heartbeat`. Its resolution is 1 s, and a same-state write never moves the
     revision.
3. **The overview applies the overlay with no DB.** In `RealBackend::projects_overview`
   (`real.rs:732-742`), for an entry with no sessions while a host is up, fill
   `sessions` from `overlay.apply(resolved, &config.worktrees(), vec![])`. Do it from the
   loaded `user`, or add a `State::overview_rows` that reuses `session_rows`
   (`real.rs:205-217`) per project. This keeps the overview and `sessions_list` in step
   for every project. It touches nothing in core.
4. **No new events and no new poll.**
   - Agent hook writes move `session_revision` and reach the existing tick:
     `SessionsChanged` → the app reads `Overview` → `overview_gen` bumps → `derive_background`.
   - Pane binds and exits already send `SessionsChanged`.
   - Cost is unchanged: O(projects) every 2.5 s, quiet on heartbeats. Tests keep using
     `poll_sessions_once` and are covered by #130's `quiesce`.
5. **No-host stays stale.** `stale_iff_no_server` is the contract (and Tauri's behaviour),
   so "sandbox only" here means sandbox **with** `--terminals managed`. Don't make
   no-server rows live.

### New contract cases (`gpui/backend/src/contract.rs` plus the macro list)

Each one returns early, or asserts `Unavailable`, when `!connected(b)`, like
`launch_terminate_restart_follow_the_mock`.

- **`a_background_hook_change_reaches_the_overview`** (every world, no launch). Steps: tick
  for the baseline; `set_hook("shared-tools","bravo",Busy)`; tick; `Waiting`; tick. Each tick
  gives exactly one `SessionsChanged`. The overview entry `shared-tools` reads bravo
  `Waiting` with `stale == !connected`. A tick with no change gives none. Passes today on
  both backends: it pins the plumbing.
- **`a_launched_background_lane_shows_its_agent_s_hook_state`** (server). Steps:
  `session_launch("shared-tools", <available wt>)`, so the active project stays `proj`; the
  overview row reads `Idle`, not stale; `set_hook(.., Busy)`, tick, then `Waiting`, tick; the
  overview reads `Waiting`, not stale, `agent=Present`; `sessions_list` (active `proj`) is
  unchanged.
  - **Fails on real today** (the row reads `Idle`); passes on the mock.
  - Also: `set_active_project("shared-tools")` → `sessions_list` agrees with the overview row.
- **`a_relaunch_forgets_the_last_agent_s_prompt`** (server). Steps: launch; hook `Waiting`;
  tick; terminate (reads `Offline` whatever the hook says); launch again → `Idle`.
  - Pins item 2. The mock already sets `Idle` on launch.
- **`the_overview_and_sessions_list_agree_on_the_active_project`** (every world). For the
  active key, the overview entry's `(worktree, state, stale)` equals `sessions_list`'s,
  including after a launch in a project whose task DB doesn't exist yet. `other-proj` has no
  hook rows in `World::standard`, so this pins item 3.
- In `real_tests.rs`, add a quiet-poll check: a hook write that only refreshes the heartbeat
  (same state) sends no `SessionsChanged`. That keeps the cost and the test quiet.
  `Sandbox::write_hook` re-upserts the same state, which is enough.

### App-level test (mock, existing harness)

`focus/tests/shell.rs:157-171` (`a_background_project_posts_a_notification_naming_it`)
already covers store → notify with `cx.shown_system_notifications()`. There is no
app-level test for real in the test suite, so the contract is the seam.

### A guarded sandbox run that shows the OS notification firing

- `notify::post` (`shell/notify.rs:15-22`) calls `cx.show_system_notification` directly.
  There is **no recorder or counter seam** in production. Only the gpui test platform's
  `shown_system_notifications()` exists.
- The smoke (`focus/session_smoke.rs`, `--features perf`, `Driver` trait `:138-161`,
  `run` `:214`) never enables OS notifications. `persists()` is false, so background
  tracking is off.
- Suggested, all perf-only:
  - Add a `#[cfg(any(test, feature = "perf"))]` counter or log in `notify::post`, recording
    the posted tag and title, on the `counters.rs` pattern. Read it from the smoke.
  - Add an optional smoke phase that:
    1. calls `FocusShell::set_os_notifications(true)` (set the app identity first, as
       `Rig::enable_os` does, `shell.rs:15-24`);
    2. launches a lane in a **non-active** sandbox project;
    3. writes `Busy`, then `Waiting`, through `Sandbox::write_hook`, since the smoke already
       holds `smoke_sandbox` (`main.rs:489`);
    4. waits up to about 2 poll periods for the recorder to show the tag
       `notification_tag(key, wt)` and the title `Keitora — key/wt`.

    It records `notification_ms` in the report, then terminates. On Windows the toast really
    shows; that is acceptable in a guarded sandbox run, or have the recorder skip the
    platform call when an env var is set.
  - For manual sign-off without code: run a persisting
    `--backend real --sandbox <dir> --terminals managed`, launch a lane in a second project,
    then use a shell to write `waiting` to that project's task DB. There is no
    `gpui-sandbox` hook subcommand today; `bin/gpui-sandbox.rs` has only `--reset`, so
    adding `--hook <key> <wt> <state>` would make this scriptable.

### Files to touch

- `gpui/backend-real/src/sessions/overlay.rs`
- `gpui/backend-real/src/sessions/mod.rs` (`launch_steps`)
- `gpui/backend-real/src/real.rs` (`projects_overview`, docs)
- `gpui/backend/src/contract.rs` (cases and macro)
- `gpui/backend-real/src/sessions/tests.rs` and `real_tests.rs` (overlay units, quiet poll)
- optionally `gpui/app/src/shell/notify.rs` and `focus/session_smoke.rs` (perf recorder and
  phase)

The mock needs no change.

Risks:
- `launch_steps` writing the task DB is the backend's first session-row write. Keep it
  behind the sandbox `inside` check and the live-path guard.
- Rebase onto #130 before adding tests, so new backends are quiesced.
