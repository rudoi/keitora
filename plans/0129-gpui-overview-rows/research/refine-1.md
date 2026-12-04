# Refine 1: adversarial review of the proposal

Static review of `proposal.md` and `research/overview-rows.md` §5 against the tree at
`bb3e94bf`. Nothing was built or run. `file:line` refers to this tree.

**The root cause holds.**
- The overlay forces live lanes to `idle` (`gpui/backend-real/src/sessions/overlay.rs:89-90`,
  `running()` at `:127-131`), and that is why a background session never goes busy→waiting
  on a host.
- The poll does read every registered project's DB, active or not, including a DB that
  doesn't exist yet: `revisions()` gives `""`, and the DB appearing moves the revision
  (`poll.rs:47-79,88-94`).
- `SessionsChanged` re-reads the overview.

The plumbing is right. The **launch reset** and the **no-DB overview** need changes before
implementation, and so does the smoke proof.

---

## Blockers

### B1: the reset to `idle` turns a stale busy row into a spurious "finished" notification and hides the next real prompt

`launch_steps` (`sessions/mod.rs:429-466`) sends a single `SessionsChanged`, after `bind`.
The app's latch therefore usually sees the lane's old row and the new row in two
consecutive looks, with nothing in between.

Take a lane this backend never launched, whose row was left `busy` or `waiting` (by a
previous agent, a world seed, or a hook run outside this server). While connected it passes
through as confirmed (`overlay.rs:87-96`: neither `live` nor `known`).

- **Old row `busy`, then the reset writes `idle`.**
  - `latch_idle_from_turn(Some(Busy), Idle)` is `true` (`gpui/model/src/attention.rs:41-48`).
  - `needs_input` becomes `Idle && idle_from_turn` = true, and `before` was false, so
    `attention.rs:346-348` pushes a **Finished** news item.
  - The launch itself posts an OS notification ("needs attention") for a lane that just
    started.
- **Old row `waiting`, then `idle`.**
  - No news, because `before` is already true. But the latch is left `was=true`.
  - When the new agent really writes `waiting`, `before = needs_input(Idle, true)` is true,
    so **no news** is pushed. The first real prompt after a relaunch is swallowed.
  - The proposed smoke phase hits exactly this if the background lane it picks has a seeded
    `busy` or `waiting` row: it fails (no notification) or double-counts.

`known`-and-not-live does read `offline`, which would clear the latch. It doesn't help: the
flag write at `mod.rs:436-445` makes the lane `known`, but no event is sent until after
`bind`, so the app rarely reads the `offline` in between.

**Fix:**
- Reset the row to **`offline`**, not `idle`. It is a valid hook state
  (`crates/keitora-tasks/src/model.rs:9`) and means "no agent has spoken yet".
- In `overlay.rs` `apply`, for a lane in `live`:
  - hook state `offline` (or no row) → `state = idle`, `agent = Starting`, `pid = None`,
    `stale = false`;
  - any other hook state → keep `state`, `agent = Present`, `pid = None`, `stale = false`.
- `latch_state` feeds `Starting` as `Offline` (`attention.rs:52-57`). So:
  - busy→(launch) clears the latch with no news;
  - offline→idle is silent;
  - offline→waiting is news, which is correct.
- The row still reads `Idle` for the existing `launch_terminate_restart_follow_the_mock`
  state check.
- It also makes the agent's first write of any state (`idle` included) a revision change.
- The rejected heartbeat alternative (D3) is not needed.
- **Mock:** `session_launch` should set `agent = Starting` (`mock.rs:1209-1213`), and
  `set_session` should set `agent = Present`. So "the mock needs no change" no longer holds.
  Add the agent check to `a_relaunch_forgets_the_last_agent_s_prompt`.
- **New contract case:** seed `shared-tools/bravo` `busy` (no launch), tick, launch it.
  The overview row reads `Idle`/`Starting`, and a background latch stepped over the
  before and after rows produces no news. Test the latch part in the store tests with the
  two overview values.

If `offline` is unacceptable (the drive gate reads hook `offline` as "driver offline",
`crates/keitora-cli/src/gate.rs:617`), the fallback is: keep resetting to `idle`, but send
a `SessionsChanged` after the flag write and before `create`. That is weaker, because the
app may coalesce the two reads.

### B2: the reset happens after the agent starts; it races the agent's first hook write and opens a read race

The research puts the reset "after `map.bind`, before the events" (§5 item 2). By then
`run_agent` (`mod.rs:448`) has already started the agent.

- **A real agent's first hook write can be overwritten.** For example, `busy` from an agent
  launched with an initial prompt. The lane then reads idle while it works, and its later
  `idle` (turn end) is idle→idle, so no "finished" news is pushed.
- **Reads run on the backend worker, and launches run on the session worker**
  (`real.rs:539-549`). Between `bind` (`:452`) and the reset, an overview read sees `live`
  together with the old hook row, which feeds B1's spurious transitions directly.

**Fix:**
- Do the reset in `launch_steps` **after `self.close(..)` and before `self.host.create(..)`**
  (`mod.rs:446-447`).
- At that point the lane is `known` (the first `write_flags`) and not live, so it reads
  `offline` whatever the row says. The reset is invisible, and the agent can only write
  after it.
- A reset that fails fails the launch before any pane exists. `launch()` already calls
  `map.settled` on error (`mod.rs:395-398`), and `resume` logs and continues (`:216-224`).

---

## Majors

### M1: "fill the overview with the overlay when an entry has no sessions" conflates *no DB* with *locked or unreadable DB*

`project_overview` turns a failed `open_read_only` *or* a failed read into "no rows"
(`crates/keitora-core/src/projects/overview.rs:58-63`, `unwrap_or_default`). The read-only
busy timeout is 200 ms (`local_store.rs:174`).

The poll fires precisely because an agent just wrote the DB, so the overview read right
after it is the one most likely to hit the writer's lock. §5 item 3 says "for an entry with
no sessions while a host is up, fill `sessions` from `overlay.apply(.., vec![])`". On a
locked read, a live lane that was `busy` then reads `idle`, and B1's busy→idle path posts a
spurious **Finished** notification. The next read flips it back.

**Fix:**
- Apply the overlay to the no-rows case only when the DB file **does not exist**, mirroring
  `State::session_rows` (`real.rs:212-215`: `open_task_db` → `None` only for `!db.exists()`).
- Cleanest: give `SessionSource` a default method, for example
  `fn sessions_without_db(&self, project, config) -> Vec<WorktreeSession> { Vec::new() }`.
  - Call it from `project_overview` only when `!pc.tasks.db_path.exists()`.
  - `SessionOverlay` overrides it with `self.apply(project, &config.worktrees(), vec![])`.
  - One resolution per project, and no second `effective_config` in `real.rs`.
- Leave the locked-DB case as it is today: empty rows reset the latch and reseed silently,
  per 0124 V6.
- Record in the plan that the locked case can swallow a transition. A rare miss is
  acceptable; a false alert is not.
- **Contract:** `the_overview_and_sessions_list_agree_on_the_active_project` should also
  cover a project whose DB exists but has zero rows (its overlay applies through
  `sessions()`).

### M2: the smoke must wait for the overview to show the launched lane before writing `waiting`

`derive_background` steps once per changed overview (`gpui/app/src/store.rs:950-953`), and
a latch's first non-empty look is a **silent seed** (`attention.rs:285-305`). The
background project (`other-proj` in `World::standard`) may have no rows before the launch.

If the launch's `SessionsChanged` and the smoke's `waiting` write both land before the app
reads the overview, the first look is already `waiting`. It seeds silently, so no
notification fires and the run fails intermittently.

**Fix:** the phase's steps are:
1. Turn tracking on.
2. Launch.
3. **Wait** until the store's overview has the lane, through the store, not the backend:
   - **with B1 adopted:** reads `Idle`/`Starting`;
   - **without it:** reads `Idle`.
4. Only then write `waiting`.
5. Wait up to about 2 × `POLL_PERIOD`.

Also:
- Choose a lane whose DB row, if any, is not `busy` or `waiting` (or rely on B1).
- Record the chosen lane and its pre-launch row in the report.

### M3: turning notifications on in the smoke doesn't compile as proposed

`FocusShell::set_os_notifications` is `#[cfg(test)]` (`gpui/app/src/focus/mod.rs:570-574`).
The smoke builds with `--features perf`, not `test`.

**Fix:** gate it with `#[cfg(any(test, feature = "perf"))]`. Call it at the start of the
background phase, and call it with `false` at the end of the phase, as the proposal says
("for that phase only"). Note that it calls `set_background_tracking(true)`, which reseeds
every background latch silently (`store.rs:905-920`). That is fine, and it is why M2's
ordering matters.

### M4: a process-wide counter with an "exactly one" assertion is ambiguous, and racy in unit tests

- **Unit tests race.** `notify::post` runs in the gpui shell tests
  (`focus/tests/shell.rs:53-202`, through `enable_os`), and cargo runs those tests on
  parallel threads. Any unit test that asserts an exact delta on a process-wide atomic is
  flaky.
- **The count can't say what posted.** In the smoke, foreground (active-project) news also
  goes to the OS on Windows (`news_route(.., os=true)`, `focus/mod.rs:750-757`), so the
  count doesn't show that the *background* path posted.
- **A post is not a delivery.** The Windows platform swallows show errors (`.log_err()`,
  `gpui/vendor/gpui-pre-windows/src/platform.rs:1006-1017`). Focus Assist or disabled
  notifications still count as a post.

**Fix:**
- Record the posted notifications, not just a count. Under
  `#[cfg(any(test, feature = "perf"))]`, `notify::post` pushes `(tag, title, background)`
  into a bounded `Mutex<Vec<..>>` in `counters.rs`. `AttentionNews.background` is
  available at the call site.
- The smoke asserts: exactly one new record with
  `tag == notification_tag(bg_key, wt)` and `background == true`, and none for that tag
  before the `waiting` write.
- Unit tests keep using `cx.shown_system_notifications()`. If they read the recorder at all,
  they filter by a tag unique to the test, never by a global count.
- Report the claim honestly: "the app posted the OS notification". The OS showing it is
  confirmed by the human in the sign-off checklist.

### M5: the new DB write runs on the session worker, which #130's `quiesce` doesn't drain

`quiesce` on the #130 branch stops the poll, drains the backend worker and the settings
worker. It does **not** drain the session worker (`git show 5b3fea4d:gpui/backend-real/src/real.rs`,
`quiesce` at `:518-530`).

The session worker's first job is `boot` → `resume` → `launch_target`
(`mod.rs:139-161,212-224`). After this change, every resumed or launched lane also opens
and writes a task DB. A test that drops its sandbox while a launch or resume is queued has
the same race #130 fixed for the poll: `effective_config` re-resolves against a
half-deleted tree and can fall back to the default `~/.keitora` DB path.

`inside()` refuses that path before any open, as long as the check comes first (see m1). The
test still gets a noisy `eprintln` from the refused resume, and the guarantee rests on
ordering alone.

**Fix:**
- With D5's rebase, extend `quiesce` to block on a no-op `session_job`, as
  `wait_for_sessions` does (`real.rs:599-604`), before the temp dir goes.
- Add a test that a backend with a queued resume, then quiesced and dropped, writes
  nothing outside its sandbox.

---

## Minors

**m1. The write opener: check before opening, keep the task pointer, name the DB in `Target`.**
- `LocalStore::open` → `open_conn` runs `create_dir_all(parent)` before opening, and sets
  WAL and a 3 s busy timeout (`crates/keitora-tasks/src/sqlite_backend.rs:34-59`).
  `init_schema` then writes the schema.
- So `inside(&paths.root, &db)` must run **before** `LocalStore::open`. Otherwise a parent
  directory outside the sandbox could be created even though the open is later refused.
- Add `db: PathBuf` to `Target` (`mod.rs:78-83`), resolved from the same `config` in
  `target_in` (`:301-303`), so one resolution serves both the worktree and the DB.
- `session_upsert(wt, "offline", None, None)` nulls `current_task_id`, and for any state
  other than `waiting` it withdraws pending drive prompts (`local_store.rs:205-245`).
  - Withdrawing is right for a fresh agent.
  - To keep the task pointer, pass `local.active_task_id(wt).ok().flatten()`, as the hook
    does (`crates/keitora-cli/src/main.rs:610-611`).
- It needs `#[allow(clippy::disallowed_methods)]` with a reason, as in `tasks.rs:100-101`.
- The `inside` check is sound against `..` in `db_path`: `canonical` resolves it through
  the nearest existing ancestor (`crates/keitora-tasks/src/path_key.rs:57-82`).

**m2. Thread safety of the write: fine, with one caveat.** The session worker opens its own
connection, and SQLite serializes it against the backend worker's read-only handles. A held
writer lock can block the session worker for up to 3 s, delaying that launch but not reads.
Do not route the write through the backend worker's `ReadStores` cache (read-only).

**m3. A live lane whose agent wrote `offline` (SessionEnd) before the pane closed.** With B1's
mapping it reads `idle`/`Starting` until the pane ends (`86e034e6` ends panes with their
agent). That is acceptable and transient. Say so in the overlay docs (`overlay.rs:1-6`), and
update `real.rs:1-12` as planned.

**m4. A key mismatch between overlay and hook rows is silent.**
- `live` is keyed by the config worktree name passed to launch. Hook rows are keyed by what
  the hook writes as `me`. `reconciled_sessions_in` drops a row whose name isn't an exact,
  case-sensitive configured name (`crates/keitora-core/src/projects/sessions.rs:44-57`).
- A hook that wrote `Alpha` for configured `alpha` would leave the lane on the added
  `idle`/`Starting` row forever, with no attention and no error. The smoke writes through
  `Sandbox::write_hook` with the config name, so it can't catch this.
- **Fix:**
  - Add a smoke precondition: `Sandbox::task_db(key)` (`sandbox.rs:426-428`) canonically
    equals the registry's resolved `effective_config(pref).tasks.db_path`, so the writer and
    the reader use one file.
  - In the plan's limits, note that the smoke doesn't exercise the hook command's worktree
    derivation; the live sign-off does.

**m5. Unknown lanes still pass hook rows through as confirmed.** A never-launched lane on a
connected sandbox server shows its DB row as live (`overlay.rs:87-96`), although on a sandbox
nothing but this server can run an agent. `a_background_hook_change_reaches_the_overview`
relies on this. Keep it, since it is Tauri parity for agents outside the server, but state it
as a deliberate decision. Startup is safe because the first look seeds silently.

**m6. Mock and real disagree on a hook write after terminate.** Real reads `Offline`
(`known`, not live). The mock's `set_session` overwrites the row's state (`mock.rs:3033-3034`).
The proposed relaunch case writes the hook before terminating, so it never sees this. Either
pin it (`terminate`, then `set_hook(Waiting)`, then the row reads `Offline`), which makes the
mock's `set_session` keep `Offline` on a terminated lane, or record it as an accepted
divergence.

**m7. The smoke's toast writes the user's registry, and the toast outlives the run.**
- The first OS post registers the AppUserModelID under
  `HKCU\Software\Classes\AppUserModelId\<APP_ID>`
  (`gpui/vendor/gpui-pre-windows/src/system_notifications.rs:190-197`).
  - That is outside the sandbox. It is not one of the forbidden paths, and the preview app
    already writes it, but the guard list should say so.
- The toast also stays in the Action Center after the run.
- **Fix:** in cleanup, call `cx.dismiss_system_notification(tag)`, and list the HKCU key in
  the e2e guard notes.
- Do the smoke's `write_hook` off the UI thread (on the background executor).

**m8. The quiet-poll test.** The first `write_hook` creates the DB, which changes the DB set.
Write the row once, tick (the baseline), then re-write the same state and assert zero
`SessionsChanged`. Also assert `session_poll_panics() == 0`.

**m9. Cost claim.** It is unchanged only if M1 uses a `SessionSource` method. Post-processing
in `real.rs` re-runs `effective_config` (a `keitora.toml` read) per project per overview read.

---

## Rules check

- **Live herdr:** untouched. The host exists only on a sandbox home (`real.rs:536-539`).
- **`%USERPROFILE%\.keitora` and `%APPDATA%\keitora`:** never written, provided `inside()`
  runs before the open (m1) and `quiesce` covers the session worker (M5).
- **keitora-tasks methods:** only `LocalStore::open(explicit path)` and `session_upsert` are
  new, both on an explicit path. No `UserConfig::save`, no `load()` without a path, and no
  default-home resolution beyond the `effective_config` reads the backend already does.
- **Noisy or spinning tests:** none, given M5 and m8.
- **Placeholder names:** the plan documents use the placeholder names (`proj`,
  `shared-tools`, `other-proj`, `alpha`, `bravo`).

## Verdict

**The design changes materially: yes.**

The root cause, the "no new events, no new poll" approach and the sandbox-only scope stand.
These must change:

1. **The reset** writes `offline` and happens **before the pane is created**, with the
   overlay showing a live, not-yet-spoken lane as `idle` + `Starting` (B1, B2). As proposed,
   the reset causes a spurious "finished" notification on launch, can swallow the first real
   prompt after a relaunch, and races the agent's first hook write.
2. **The no-DB overview** applies only when the DB file is absent, never on a locked read
   (M1). As proposed, it turns a lock contention blip into a false alert.
3. **The smoke proof** needs:
   - an ordering wait (M2);
   - a perf-gated `set_os_notifications` (M3);
   - a tag-and-`background` recorder instead of a bare count (M4);
   - `quiesce` covering the session worker (M5).

   Writing `waiting` from the smoke proves the overlay → poll → background latch → post
   path. It does not prove the hook command's own path. The live sign-off covers that (m4).
