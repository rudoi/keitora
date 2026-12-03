# Refine 2: adversarial review of the revised design

This is a static review of `proposal.md` § "Refine cycle 1: binding revisions" against the tree at
`403551fa`. Nothing was built or run, and `file:line` refers to this tree. Only the revised design
is checked here. The root cause, the plumbing and the rules findings from `refine-1.md` were not
re-litigated.

**Summary:** no blockers, three majors, nine minors. The revised design fixes both alert bugs.
What remains is implementation detail: the mock has to promote `Starting` wherever its agent
"speaks", the no-DB overlay path needs a test that can reach it, and the smoke phase needs
cleanup wiring.

---

## 1. Do the offline reset and the `idle`+`Starting` overlay fix both alert bugs? Yes

The latch facts:
- `latch_state` feeds `Starting` as `Offline` (`gpui/model/src/attention.rs:52-57`).
- `latch_idle_from_turn(_, Offline, _) = false` (`:41-48`).
- `before` uses the previous *latch* state; `now` uses the row's displayed `state` with the new
  latch (`:330-332`).

**Bug A: an old `busy` makes the launch post a spurious "finished".**
- Before the launch: prev = `Busy`, `was = false`.
- After the launch: the row reads `Idle`/`Starting`, so `latch_in = Offline` and `next = false`.
- Then `now = needs_input(Idle, false) = false`, so there is no news and no kind.
- If the app reads between the first `write_flags` (`sessions/mod.rs:436-445`) and `bind`
  (`:452`), it sees `known`-not-live → `offline` (`overlay.rs:91-94`). That is also silent.

**Bug B: an old `waiting` swallows the next real prompt.**
- Before the launch: prev = `Waiting`, `before = true`.
- After the launch: `latch_in = Offline`, `now = false`, and prev becomes `Offline`.
- The new agent's `waiting` gives `before = needs_input(Offline, false) = false` and `now = true`,
  so it is news.

**The agent's first write after the reset.** The new agent writes `idle` (SessionStart, as in
`src-tauri/src/antigravity_hooks.rs:31`). The row becomes `Idle`/`Present`, and
`latch_idle_from_turn(Some(Offline), Idle, false) = false`, so it is silent. A later
`busy`→`idle` latches "finished" as it should.

**No write can come before the reset.** The reset runs after `close()` (`:446`) and before
`host.create()` (`:447`). A launch refused earlier never resets: `require_up`, the
terminated-restart refusal and the missing agent are all checked at `:409-422`.

---

## Blockers

None.

---

## Majors

### MA1: the mock never leaves `Starting`, so a lane launched in the mock never reports "finished"

The binding revision says only "the mock's launch sets `Starting`". But the mock's agent
"speaks" in four places, and none of them touches `agent`:

| Where | What it does |
|---|---|
| `gpui/backend/src/mock.rs:2185-2193` | the ticker's wake (`Idle`→`Busy`) |
| `mock.rs:2147-2157` | the ticker's turn end (`Busy`→`Idle`) |
| `mock.rs:1684-1688` | a dispatch's injected prompt (`→Busy`) |
| `mock.rs:3033-3037` | `set_session` (the contract's `set_hook`) |

Here is what goes wrong once `mock.rs:1211` becomes `Starting`:
- Every turn of a lane launched in the mock feeds the latch `Offline`.
- `busy→idle` never latches, so the mock app never posts a **Finished** for a lane the user
  launched or dispatched to.
- `waiting` still alerts (`needs_input` ignores the latch). So the mock and real disagree in the
  exact path the new contract cases cover.
- The mock's recovery resume (`mock.rs:2063-2068`) keeps `Present` while the real resume now
  gives `Starting`. That is a second divergence.

**Fix:**
- Add one helper in `mock.rs`: `fn agent_spoke(s: &mut WorktreeSession)`. It sets
  `s.agent = Some(AgentPresence::Present)` when `s.agent == Some(Starting)` and otherwise leaves
  `agent` unchanged. Unknown lanes keep `None`, which matches real's pass-through
  (`overlay.rs:87-96` leaves `agent` as the DB row has it).
- Call it at `:1686`, `:2157`, `:2192` and in `set_session` at `:3034`.
- Set `Starting` (not `Present`) at `:1211` and at the recovery resume, `:2067`.
- Add a mock unit test: launch, `tick()` until `Busy` then `Idle`, and check that `latch_state`
  of the row is `Idle`, not `Offline`.
- Contract: in `a_relaunch_forgets_the_last_agent_s_prompt`, after `launch` assert
  `agent == Some(Starting)`. After the `set_hook(Waiting)`, assert `agent == Some(Present)`.
- Assert `agent` only after a launch or a hook write. Never assert it after terminate: real gives
  `Absent` (`overlay.rs:93`) and the mock gives `None` (`mock.rs:1119`). Never assert `pid`
  either: real gives `None` and the mock gives `Some`.

### MA2: the reset creates the task DB, so the no-DB overlay (M1) can't be reached by a launch

- The reset opens the DB with `LocalStore::open`. That runs `create_dir_all(parent)` and creates
  the file (`crates/keitora-tasks/src/sqlite_backend.rs:34-61`), then `init_schema`.
- After any launch, `project_overview` always takes the "DB exists" branch.
- So `sessions_without_db` only matters in these cases:
  - **a live lane whose DB was deleted after its launch.** This is the only case where it adds a
    row;
  - **a project that was never launched.** It has no live lanes, so `apply(.., vec![])` returns
    nothing.
- As a result, the planned contract case `the_overview_and_sessions_list_agree_on_the_active_project`
  can't exercise the M1 path through the public API. `other-proj` has no seeded rows
  (`gpui/backend/src/world.rs:162-166`), and launching it creates its DB.

**Fix:**
- Keep M1, because it keeps `sessions_list` and the overview consistent (`real.rs:216-218`). But
  test it where it can be reached:
  - **keitora-core:** add `project_overview_uses_sessions_without_db_only_when_the_file_is_missing`.
    Use a `FakeSessions` that overrides the new method to return one marker row. Assert:
    - with no DB file → the marker row;
    - with a file at `db_path` that isn't SQLite (`open_read_only` fails) → no rows, and the
      method was not called;
    - with a real DB → `sessions()` rows only.
  - **backend-real:** launch `other-proj/other-proj`, delete `Sandbox::task_db("other-proj")`,
    then assert that the overview and `sessions_list` (after `set_active_project("other-proj")`)
    both read that lane `Idle`/`Starting`.
- In the plan, record that a launch creates the project's task DB and its parent folder inside
  the sandbox. Update the doc of `project_overview` (`overview.rs:47-51`): "a missing DB yields
  the source's `sessions_without_db` rows".

### MA3: the smoke phase's teardown is skipped after a failure

`run` skips every op that isn't `cleans_up()` once a step fails
(`gpui/app/src/focus/session_smoke.rs:198-203,222-225`). Only `StopAll` and `Shutdown` still run.

If the background phase fails between `set_os_notifications(true)` and its end, three things are
left behind:
- notifications stay on;
- background tracking stays on;
- the toast stays undismissed (m7 of `refine-1`).

Stop-all and shutdown still run. But their `SessionsChanged` can step the background latch and
post again, which muddies the recorder and the report.

**Fix:**
- Split the phase into two parts:
  1. `Op::Background`: tracking and notifications on, launch the `other-proj` lane, wait for the
     overview, write `waiting`, then wait for the recorder.
  2. `Op::BackgroundOff`: `set_os_notifications(false)`, then `dismiss_system_notification(tag)`.
     Include it in `cleans_up()`, and put it in `PLAN` **before** `("stop_all", Op::StopAll)`.
- Add both to `Driver` (`:136-161`) and to the test fake driver.
- Extend the plan-order test so `BackgroundOff` runs after a failed `Background`.

---

## Minors

**mi1: `Starting` lasts forever for an agent whose hooks never write. That is acceptable; say so.**
- The sandbox's fake agent writes no hooks (`gpui/backend-real/src/sandbox.rs:47`). Its lanes
  read `Idle`/`Starting` until the smoke writes.
- No gpui view reads `AgentPresence`: the only reader is `latch_state`. So the UI shows a plain
  idle lane, and attention stays quiet, which is correct with no hook evidence.
- Real agents leave `Starting` on their SessionStart `idle`.
- Tauri differs: there `Starting` reads `busy`, then `Absent`/`offline` after a 60 s grace
  (`src-tauri/src/engine/derive.rs:300-315`).
- **Fix:** add a line to the overlay module doc (`overlay.rs:1-6`) and to D2: "a live lane whose
  agent hasn't written reads `idle`/`Starting` indefinitely (no grace timer); attention ignores
  it".

**mi2: the old agent can write late on a restart.**
- `close()` (`mod.rs:374-380`) returns before the closed agent's own hooks necessarily finish.
- A late `offline` (SessionEnd) is harmless.
- A late `idle` makes the new lane read `Idle`/`Present` before its agent has spoken. That is
  silent (`Offline`→`Idle` doesn't latch), so it can't cause a false alert.
- **Fix:** note it in the overlay doc next to refine-1's m3. No code change.

**mi3: what a failed reset leaves behind.**
- The reset runs after the first `write_flags` (which clears `terminated`) and after `close()`.
- So a failed reset on a terminated lane clears its terminated flag. On a restart, it leaves the
  lane with no pane while its flag stays live, so the next boot resumes it.
- That is exactly what a failed `create` does today, so it is consistent.
- **Fix:** add a test, `a_failed_reset_creates_no_pane_and_settles_the_map`. Make the DB path a
  directory so `open` fails, then assert:
  - `host.calls()` has no `create`;
  - `map.settled` fired (the `a_refused_restart_tells_the_pane_source_at_once` pattern,
    `sessions/tests.rs:575`);
  - the error is `Failed`.

**mi4: the overview's missing-file check should not treat an unreadable path as missing.**
- `Path::exists()` returns `false` on any metadata error. A DB under a folder the process can't
  stat would take the overlay branch, which brings back M1's false-alert path (`busy`→`idle`).
- **Fix:** in `project_overview`, branch on `matches!(pc.tasks.db_path.try_exists(), Ok(false))`.
- `open_task_db` (`real.rs:474-481`) can stay as it is: it then errors and doesn't overlay. Or
  align it the same way.

**mi5: hook `offline` on a live lane: the mock and real disagree.**
- Real maps it to `Idle`/`Starting`.
- The mock's `set_session(Offline)` gives `Offline` with an unchanged `agent`.
- **Fix:** either:
  - make the mock's `set_session` mirror real. If the lane has a gen bumped since its last
    terminate and `state == Offline`, store `Idle` + `Starting`. Pin it with a contract case:
    `launch`, then `set_hook(Offline)`, then the row reads `Idle`/`Starting`;
  - or list it beside m6 of refine-1 as an accepted divergence. The simpler choice is the second.

**mi6: one DB path, one resolution.**
- Add `db: PathBuf` to `Target` (`mod.rs:80-84`), filled from the same `config` in `target_in`
  (`:313`).
- Run `crate::sandbox::inside(&self.paths.root, &t.db)` before `LocalStore::open`, under
  `#[allow(clippy::disallowed_methods)]` with a reason, as in `tasks.rs:100-101`.
- Do not gate it on `config.tasks.backend == "sqlite"` as `tasks.rs:60-65` does. Hook rows live in
  the local DB whatever the task backend is.
- With this, the reset adds no `effective_config` call, so the resume race before quiesce lands
  can't add a default-path resolution. In a test build that would abort the process
  (`crates/keitora-tasks/src/live_guard.rs:1-11`).

**mi7: until the rebase onto quiesce (M5).**
- A reset racing a TempDir drop would re-create `<tmp>/home/<key>/` through `create_dir_all`. That
  is junk in `%TEMP%`, not a forbidden path.
- The `backend()` helper already blocks on `wait_for_sessions` (`sessions/tests.rs:36-37`).
- **Fix:** every new resume or reset test must use that helper, or call `wait_for_sessions`
  before dropping.

**mi8: the smoke's wait budget is tight.**
- "About 2 × `POLL_PERIOD`" is 5 s. The latency is one tick (≤2.5 s), plus the backend worker's
  overview read, plus a store update, all on a loaded machine.
- **Fix:** wait up to `4 * POLL_PERIOD` (10 s) for the record.
- Make the overview precondition explicit as "the store's overview has the lane with
  `agent == Some(Starting)`". `state == Idle` alone also matches a stale row from an earlier run
  on a reused sandbox.
- Before writing, assert that no record with that tag exists.

**mi9: the recorder.**
- **Gating:** keep it under `#[cfg(any(test, feature = "perf"))]` in `counters.rs`, written from
  `notify::post` (`shell/notify.rs:15-22`), and bound it (for example, the last 64 entries).
- **Unit tests:** they may read it only filtered by a tag unique to the test.
- **Perf runs:**
  - they have `features.os_notifications == false` (`shell/mod.rs:122-130`), so
    `handle_clicks` (`main.rs:649-651`) is never installed. Clicking the smoke's toast does
    nothing, which is another reason to dismiss it in `BackgroundOff`;
  - the app identity is set because the smoke isn't offscreen (`main.rs:436-438`).
  - The AUMID registration only rewrites `DisplayName` with the same value
    (`gpui/vendor/gpui-pre-windows/src/system_notifications.rs:190-197`). Keep it in the e2e
    guard notes.

---

## Other questions

**Terminate, restart, resume, stop-all, shutdown.**
- **terminate** is unchanged: no reset, and `known`-not-live reads `offline`.
- **restart** (restart → `close` → reset → `create`) is covered above (mi2, mi3).
- **stop_all** (`mod.rs:494-514`) only clears live flags. Every lane becomes `known`-not-live →
  `offline` while the server is up. The reset rows don't matter.
- **shutdown, restart_daemon and an exit:** the rows read as written and `stale`. A stale row
  keeps its last kind (`attention.rs:324-329`). The next boot's resume resets the rows again.

**Startup resume on the session worker** (`mod.rs:138-161,214-224`):
- The app's first overview may come before the server is up. It then seeds silently from stale
  rows.
- After the start, the lanes are `known`-not-live → `offline`, then resumed → `Idle`/`Starting`.
  No step produces news.
- A reset that fails during resume is logged and skipped (`:220-222`). The flag stays live for
  the next boot.
- The poll's baseline may be taken before the resume's resets. Those resets then move the
  revision once, giving one extra `SessionsChanged`, which is harmless.

**M1 through `SessionSource`.** Yes, it fits cleanly:
- Add a default method to the trait (`crates/keitora-core/src/projects/mod.rs:33-46`), returning
  `Vec::new()`.
- Call it in `project_overview` (`overview.rs:52-64`) before `pc` moves into
  `Config::from_project`, on `matches!(try_exists, Ok(false))` (mi4).
- `SessionOverlay` overrides it with `self.apply(project, &config.worktrees(), Vec::new())`.
- `HookRows`, the Tauri `HostSessions` (`src-tauri/src/host.rs:43`) and `FakeSessions` inherit the
  no-op, so Tauri's behaviour is unchanged. The existing test
  `project_overview_without_db_lists_worktrees_and_creates_nothing` still holds: it counts
  `sessions()` reads, not the new method's.
- The only cost is one `metadata` call per project per overview read. The catch is MA2.

**The recorder plus the smoke's wait (M2, M4).** Sound, given MA3 and mi8:
- `set_os_notifications(true)` → `set_background_tracking(true)` seeds every background latch
  silently at once (`gpui/app/src/store.rs:905-920`). This includes `shared-tools/bravo`'s seeded
  `waiting`, so that lane never posts.
- `other-proj` has no rows before the launch, so its first non-empty look is the launch's
  `Idle`/`Starting` (a silent seed).
- The `waiting` that follows is news, and on Windows it routes to the OS (`news_route`,
  `attention.rs:190-203`; `focus/mod.rs:745-758`).
- A reused sandbox whose `other-proj` row was left `waiting` by an earlier run is handled by B1.
  The lane is `known` → `offline`, then `Starting`.

---

## Rules check

- **Live herdr:** untouched. Sessions exist only with a sandbox host (`real.rs:544-547`), and the
  smoke drives the sandbox's server.
- **`%USERPROFILE%\.keitora` and `%APPDATA%\keitora`:** never written:
  - the reset writes only `inside(root, db)` paths, checked before the open (mi6);
  - the smoke writes through `Sandbox::write_hook` (`sandbox.rs:336-352`) into
    `Sandbox::task_db` (`:426-428`).

  The one write outside the sandbox is the HKCU AUMID value (mi9). It is not one of the
  forbidden paths, and it is noted.
- **keitora-tasks methods:** the new ones are `LocalStore::open(explicit path)`,
  `active_task_id` and `session_upsert`. They write only the explicit DB, and none saves a config
  or resolves a default path. Nothing new calls `UserConfig::load()` or `save()`.
- **Tests quiet and temp-homed:**
  - every new real test uses the sandbox TempDir helper, which waits for the session worker
    (mi7);
  - the keitora-core test uses `EnvOverride::isolated()` and a TempDir, as `overview.rs:106-107`
    does;
  - the new paths add no `eprintln` apart from the existing resume refusal.
- **Placeholder names:** only `proj`, `other-proj`, `shared-tools`, `alpha` and `bravo` are used.

## Verdict

**Does the design change materially again? No.**

The offline reset before `create`, with live lanes that haven't spoken read as `idle`+`Starting`,
fixes both alert bugs and adds no new false alerts. M1 fits `SessionSource` as a default method.
M2, M3 and M4 are sound.

The required changes are implementation-level:
- the mock promotes `Starting`→`Present` wherever its agent speaks, and its resume uses
  `Starting` (MA1);
- the no-DB path gets tests that can reach it, and the plan records that a launch creates the
  DB (MA2);
- the smoke's teardown becomes a cleanup op (MA3);
- the minors above.
