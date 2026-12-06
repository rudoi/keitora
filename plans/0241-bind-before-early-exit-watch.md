# 0241 — Bind new and resumed panes before the early-exit watch ends

Task #241. Branch `llm/<user>/keitora/0241-bind-before-early-exit-watch`.
Findings this builds on: `plans/0237-perf-baseline-at-scale/results.md` (ranked map item 2).

Reading convention: **Decision** lines are binding. **Assumption** lines state something the
design relies on, checked in the source (where named). **Open** lines are still to be decided
(there are none left). Code never carries task numbers or stage names (`AGENTS.md`).

## Goal

A new session on the scale home takes 2,418 ms (warm p50) from click to painted pane, and
2,059 ms of that is "seen to bound". The agent already runs in its pane, but the launch waits out
`EARLY_EXIT_WINDOW` (2 s) before it binds the pane, so the view stays blank.

Bind the pane as soon as the agent is seen, so the view attaches and paints at once. Keep the
early-exit watch where it is: inline, on the session worker, inside the launch, with the lane
still `pending`. Everything that reads the launch's result keeps today's meaning. That covers the
transfer phases, the handoff, drive replies, moved-session results, recovery reports and pacing,
and the saved flags.

**Judged by** `session-start-scale-home` (`tools/keitora-harness/src/session_start.rs`):
`stages.seen_to_bound.p50_ms` under 100 ms and `warm_total_ms.p50` under 500 ms. Both are
measured from the launch call to the first painted frame (the stamps `wait_seen`, `bind_as`,
`pipe_open`, `first_painted` in `STAMPS`, lines 37-46). The view attaches on the bind itself, not
when the launch call returns: an open that finds a binding attaches at once
(`keitora-surfaces/src/pane_source.rs:241`), and one that is waiting attaches on the bind it hears
(`pane_source.rs:255`).

## Scope

**In**
- `crates/keitora-live/src/sessions/`: bind on seen, then the inline watch, an inline fallback
  that rebinds, and the module doc.
- Readers of a session binding on other threads treat a lane whose launch is still under way as
  "not running", as they do today while it has no binding (the table in §2).
- The focus pane: a pane whose stream ends while its lane's launch is still pending attaches
  again instead of showing "session ended" (§3).
- Tests for all of the above, and a re-baseline of `session-start-scale-home`.

**Out**
- Reboot resume keeps its 2 s per lane on the session worker. That belongs to the parallel-resume
  task (ranked map item 1). The recovery machine does not change.
- What counts as an early exit, the window's length, and the fallback ladder.
- Fresh launches: they are not watched, and they already bind straight after seen.
- New backend events and new recovery inputs (not needed with an inline watch).
- The overlay copy: `session_overlay_spec` does not change (§3, Case B).

## Refine history

- **Round 1** (person): a late exit falls back as today; recovery reports at bind with a late
  load signal; drive `wake`/`reset` do not wait for the window.
- **Round 2** (automated review: code-reference check plus adversarial design review): returning
  the launch before the watch ends breaks every caller that reads its result as "the agent
  survived":
  - the Codex transfer would show "Imported" on a fallback (`keitora-app/src/focus/transfer_phase.rs:313`);
  - the handoff would be typed at 800 ms into a dying pane and marked delivered;
  - a brought-over session's saved launch would be cleared at bind (`sessions/mod.rs:1501`), so
    `moved_waiting` (`moved.rs:126`) would never offer "try again";
  - a transfer hold taken during the window would leave a dead binding for `check_quit` to read
    as a quit;
  - recovery pacing would be lost, because production dispatch is inline
    (`ResumeDispatch::Inline`, `real/mod.rs:1682`) and the memory gate counts in-flight resumes.

  **Decision (person):** bind early and watch inline. This supersedes the round 1 recovery
  decision. The round 1 fallback decision stands, and is now simply today's inline fallback. The
  drive decision is moot, because the launch returns after the window as it does today.

## Architecture (today → after)

Today, `Sessions::launch_steps` (`sessions/mod.rs:1380`) loops: create pane → close old pane →
reset hook row → `run_agent` (`mod.rs:1273`).
- `run_agent` types the launch line and calls `pane_io::wait_seen` (up to `SEEN_CAP`).
- For a watched decision (anything but `ResumeDecision::Fresh`), it then blocks in
  `pane_io::watch_window(.., EARLY_EXIT_WINDOW)` (`mod.rs:1309`).
- `Ran::Exited` loops again one step weaker (`keitora_core::resume::next_fallback`).
- When the loop ends, `bind_as` runs (`mod.rs:1471`), then the flag writes, then the events, and
  `launch_target` clears `pending` (`mod.rs:1166-1168`).

After:

```
launch_target: set_pending(true)
  launch_steps loop:
    create ─ close old ─ reset hook ─ run_agent (type line, wait_seen) ─► bind_as  ◄── view attaches + paints here
                                                                          │
                                          watched decision only ──────────┤
                                                                          ▼
                                                  watch_window(EARLY_EXIT_WINDOW)   (lane still pending)
                                                    stayed ─► leave loop
                                                    gone   ─► unbind, close pane,
                                                              next_fallback? ─► loop again (new pane, new gen)
                                                                       none ─► (already unbound) gave_up ─► Err
  after loop (unchanged): flags (live, SavedPane, clear SavedLaunch), SessionsChanged,
                          WorktreesChanged, ResumeNotice, Codex watch_prompt, LaunchResult
launch_target: set_pending(false)   (on Err: settled)
```

## Technical design

### 1. Bind on seen, then watch inline (`sessions/mod.rs`)

- **Decision:** `run_agent` ends after `wait_seen`. It no longer calls `watch_window`
  (`mod.rs:1309-1311` goes). The `Launched` struct (`mod.rs:218`) gains a field `watch: bool`.
  `run_agent` sets it to `decision != ResumeDecision::Fresh` (the existing local `watched`) on the
  normal `Seen::Runs` return, and to `false` on the `Seen::NoPids` + `KeepUnsendable` early return
  (`mod.rs:1289-1295`), which today skips the window and keeps skipping it. `Ran::Up(Launched)`
  keeps its shape. `Seen::Gone` before seen still returns `Ran::Exited` (`mod.rs:1288`), with no
  bind, and that path is unchanged.
- **Decision:** one small private helper, `bind_pane(&self, t, wt, pane, mark) -> u64`, wraps
  `self.map.bind_as(..)` and `stamp("bind_as")`. The stamp moves with it: it now fires right after
  the bind inside the loop (so it follows `wait_seen` by microseconds), and no longer fires after
  the loop. Both bind sites call the helper: the agent site below, and the plain-shell site (the
  `agent.take()` is `None` branch, `mod.rs:1426`), which binds there with the default
  `LaunchMark` and then breaks out of the loop. A plain shell is never watched.
- **Decision:** on `Ran::Up(l)`, `launch_steps` binds `pane` at once (mark from `l.unsendable`
  and `l.via_shim`, as today), then, when `l.watch` is set, calls
  `pane_io::watch_window(&*self.host, &pane, EARLY_EXIT_WINDOW)`. The pane is moved into the
  bind, so the loop keeps a clone (`HostPane` is `Clone`) for the watch and the close.
  - **stayed** → `break` with `(launched, decision, gen)`, `gen` being what `bind_pane` returned.
    The loop's break value drops `pane` (nothing after the loop needs it) and gains `gen`.
  - **gone** → `self.map.unbind(&t.key, wt)`, then the same code that handles `Ran::Exited`
    today: `next_fallback` (an exact launch has none), best-effort `host.close(&pane)` ("normally
    already gone"), and the next step on a new pane, or `gave_up` when there is none. Both exits
    share that one code path (an exit before seen simply has nothing to unbind). The next step's
    `bind_pane` gets a greater generation, because `bind_as` counts up per lane.
  - The `close(&t.key, wt)` at the top of the next loop turn finds no binding (it was unbound),
    so it closes nothing twice.
- **Decision:** the code after the loop no longer calls `bind_as` and holds no `gen` of its own:
  `LaunchResult.gen` is the `gen` the loop broke out with, which is the generation of the pane
  that stayed. The `saved` `SavedPane` read (`mod.rs:1483`) and the Codex `watch_prompt` read
  (`mod.rs:1515`) stay as they are: they read the binding from the map after the loop
  (`self.map.get`), and keep their `Option` handling.
  - **Assumption:** a binding cleared mid-window (the server went away, `map.clear()` on a crash)
    leaves `saved` as `None`, so `set_pane(.., None)` is written with `live: true`, and recovery
    resumes the lane on reconnect. That is what the same clear one instant after today's bind
    does. No new error is added for it.
  - **Assumption:** the flags (live, `SavedPane`, clearing `SavedLaunch`) are still written only
    after the window. So an app that quits mid-window leaves the flags as before the launch, the
    same as a quit mid-launch today. No "watch unfinished" bit is needed.
- **Decision:** `gave_up` (`mod.rs:1325`) needs its pane still listed only for its screen read
  (`self.io.read(pane, GAVE_UP_LINES)`, Codex only). After an early exit the pane is normally
  gone, so the read fails and counts as "no update screen", exactly as today for an exit before
  seen. `gave_up` is called after `unbind` and still ends with `host.close(pane)`. It never
  touches the map.
- **Assumption:** `check_quit` already skips `pending` lanes (`mod.rs:1561`,
  `.filter(|..| !self.map.pending(..))`), and `launch_target` holds `pending` across the whole
  launch (`mod.rs:1166-1168`). So a pane that exits during the window is never read as a quit. It
  also runs on the same worker, after the launch.
- **Decision:** the module doc's "an agent that exits at once" paragraph (`mod.rs:29-35`) says the
  pane is bound when seen, and the watch runs while the lane is pending. Nothing else is renamed.

### 2. Readers of a binding outside the launch path

During the window a lane now has a binding while `pending` is set. Today it has none. Every
reader on another thread must see what it sees today.

- **Decision:** `SessionMap` (`sessions/map.rs`) gets two reads that treat a pending lane as
  having no binding: `started_get(key, wt) -> Option<Binding>` and
  `started_all() -> Vec<((String, String), Binding)>`. Each takes the map's one lock once, so the
  binding and `pending` are read together. `get`, `all` and `len` stay raw, for the launch path,
  the session worker and the pane feed.
- **Decision:** the readers marked "started" in the table switch to those two reads. Where the
  reader already refuses an absent binding with an error, it gets that same error for free
  (`not_running(wt)` for `SessionPanes`).
- **Assumption:** the session worker runs `launch`, `restart`, `terminate`, `stop_all`,
  `shutdown`, `resume_current` and, through `on_worker`, the moved-session reads
  (`migrate/apply.rs:19-24`, `real/surface/sessions.rs`, `real/exec.rs:300`), one job at a time. A
  reader marked "worker" therefore never runs while a launch is half done.

| Reader | Where | Decision |
|---|---|---|
| `Sessions::resume_current` AlreadyRunning check | `sessions/mod.rs:785` | Harmless: already tests `get().is_some() \|\| pending`. Worker. |
| `Sessions::close` (old-pane close at the top of the loop) | `mod.rs:1066` | Harmless: launch path and worker (`release`, `stop_all`, `terminate`), raw read wanted. |
| `close_failed` | `mod.rs:1366` | Harmless: launch path, reads the old binding on purpose. |
| Post-loop `SavedPane` read and Codex watch read | `mod.rs:1483`, `1515` | Harmless: launch path, raw read wanted (§1). |
| `check_quit` | `mod.rs:1552-1582` | Harmless: skips pending lanes (§1). Worker. |
| `terminate`'s `get().is_some()` | `mod.rs:1697` | Harmless: worker, after the launch. |
| `release_project`, `stop_all` (`map.all()`) | `mod.rs:1720`, `1741` | Harmless: worker, after the launch. |
| `daemon_info` `session_count` (`map.len()`), `hints()` | `mod.rs:949`, `973` | Harmless, and no change: any thread, but they only count panes (rail counts, the dock, the quit confirmation). A starting agent's pane is a running pane. |
| `moved_result`, `moved_waiting`, `moved_choose` | `moved.rs:106`, `126`, `160` | Harmless: worker, after the launch (`moved_choose` already tests `pending`). |
| `SessionOverlay::build` (`map.all()`) | `sessions/overlay.rs:62` | **Change** to `started_all()`: the rail's row is rebuilt on any hook event, and must not read "starting" or "present" for a lane whose flags are not written until the window ends. |
| `SessionPanes::binding` (feeds `ready_binding`, `write_handoff`, `lane_agent`, `write_line`, `prompt_live_agent`, `kill`, `is_live`) | `sessions/pane_io.rs:462` | **Change** to `started_get`. One edit refuses drives, prompts, the Codex handoff and a transfer's `kill` (a `kill` that finds no binding returns `Ok(())` and closes nothing, which stops a flow from closing a pane mid-launch). |
| `SessionPanes::live_gen` | `pane_io.rs:592` | **Change** to `started_get` (a transfer compares generations through it). |
| `SessionReader::read` (drive `read`) | `pane_io.rs:654` | Harmless: read-only, and a screen read of a starting pane has no side effect. Raw read kept. |
| `State::session_gen` | `real/mod.rs:1115` | **Change** to `started_get`. Its callers follow: `drive_live.rs:124` (`own`), `drive_serve.rs:516` (`running`) and `592`, `tasks.rs:417` (`dispatch_lane` live), `tasks.rs:462` (`runs_agent_lane`), `flows/agent_update.rs:322` (the Codex update-screen watch). |
| `State::pane_runs_agent` | `real/mod.rs:1122` | **Change** to `started_get` (callers `tasks.rs:430`, `462`). |
| `State::pane_foreground` | `real/mod.rs:1141` | **Change** to `started_get` (caller `drive_serve.rs:522`). |
| `State::live_sessions` (`map().all()`) | `real/mod.rs:1203` | **Change** to `started_all()`: a lane mid-launch is not a running session to offer an agent update for. |
| Turn engine pass (`map().all()`) | `flows/turns.rs:219` | **Change** to `started_all()`: no delivery can be in flight into a lane that takes no sends, and a pane that dies mid-window must not be judged as a vanished lane. |
| Pane feed (`BindingFeed for SessionMap`, `pane_source`) | `sessions/map.rs:231`, `real/exec.rs:231` | Keep raw: this is the reader that must see the early binding. |
| Harness readers | `tools/keitora-harness/src/resume_perf.rs:444`, `session_smoke.rs:949` | Harmless: measurement code, read after recovery settled or read-only. |

- **Assumption:** `flows/agent_update.rs:322` (the Codex watch) now reads through `started_get`.
  The watch is spawned inside the launch and sleeps 500 ms before its first look
  (`WATCH.first`), while `pending` clears a few milliseconds after the spawn (the flag writes
  and events are the only work left). So its first look sees a settled lane. If a look did land
  while `pending` was still set, the watch would end without telling the rail, which is
  harmless (it is a best-effort hint).
- The person's own keystrokes go straight to the pane over its stream, not through
  `PaneControl`, and they stay allowed. Input typed into a pane that then exits is lost, as with
  an agent that dies at any other time.
- A launch that restarts a live lane: its old pane is closed at the top of the first loop turn,
  so a reader that sees the old binding between `set_pending(true)` and that close now sees none.
  That is the instant the old agent is being killed by this launch, so it is harmless.

### 3. What the focus pane shows (`keitora-app`, `keitora-surfaces`, `keitora-terminal`)

Facts checked in the source:
- `TerminalPane::stream_ended` (`focus/pane.rs:1324`) drops the session (`drop_session(false)`:
  the source's open entry and its attached generation stay) and, unless the pane is terminated or
  recovery holds it, sets `Status::Ended` with the stream's end text (`stream_end`,
  `keitora-terminal/src/pane_status.rs:163`).
- `session_changed` (`pane.rs:1050`) runs on every change of the lane's session. It opens again
  when `wants_reopen` (`pane.rs:1057`; `pane_source.rs:331`) says a binding with a greater
  generation than the attached one exists.
- `open_again(true)` (`pane.rs:1065`) drops the session, tells the source to `restart` (the
  source's next open waits for a binding newer than the attached generation, `pane_source.rs:218`
  with the `floor`/`newer` logic), clears the model, sets `Attaching` and opens. That open
  attaches the moment a newer binding exists (`pane_source.rs:255`). If the launch settles with
  no newer binding it gives up (`give_up`, `pane_source.rs:148`): it attaches to a binding that
  still runs, else fails with `no session started in <wt>`, which `opened` (`pane.rs:1153`) turns
  into `SpawnFailed`.

- **Decision (Case A, fallback):** the pane attaches at bind. If its agent exits during the
  window, its stream ends while the lane is `pending`, and the lane rebinds at a greater
  generation. To keep "session ended" from flashing:
  - `TerminalSource` (`keitora-terminal/src/source/mod.rs`, beside `wants_reopen` at line 248)
    gets `fn launch_pending(&self, lane: &str) -> bool`, default `false`.
  - `PaneSource` implements it: split the lane with `lane_key`, and answer
    `self.shared.feed.pending(key, wt)` (`false` for a lane that does not split). No other
    source changes. No `BindingFeed` change: `pending` is already there (`pane_source.rs:63`).
  - In `stream_ended`, after the existing early return for a terminated or recovering pane and
    before `stream_end(reason)`: when `source.launch_pending(&self.lane)` is true, call
    `self.open_again(true, cx)` and return. The pane sets no failure text and never reaches
    `Status::Ended`. It is not a relaunch: `relaunches` is not bumped and no `PaneRequest` is
    emitted, because it calls `open_again`, not `relaunch` or `press`.
  - From there the existing machinery does the rest: the open waits (up to `ATTACH_WAIT`, 15 s)
    for a binding newer than the one that ended, and attaches to the fallback's pane at once. The
    pane is `Attaching` meanwhile (the dimmed backdrop, then the spinner after `SPINNER_DELAY`).
  - `wants_reopen`, `session_changed` and the `BindingFeed` contract do not change.
  - A restart or rail launch that closes the lane's old pane while its launch is pending now
    also reads `Attaching` rather than flashing "session ended". That is intended.
  - Races: if the open times out first (a very slow ladder), `give_up` attaches to a binding that
    runs, else fails; the pane then recovers by itself, because `session_changed` hears the
    later bind and `wants_reopen` is true for a lane with no open entry and a newer generation
    (`pane_source.rs:343`). If the stream's end is only processed after the launch settled
    (`pending` false), the pane takes the normal `Ended` path, and Kill & Restart is offered.
- **Decision (Case B, give up after bind):** the launch call returns `Err` as today, and the app
  stores the failure (`pane_overlay_store.rs:517` and `755`, `launch_failed`, which reaches the
  pane through `set_launch`, `focus/mod.rs:1769`, `pane.rs:1084`).
  - Verified path: the agent exits in the window → the stream ends while `pending` → Case A's
    `open_again(true)` → the lane is unbound, then the launch gives up and `pending` clears →
    the open's wait hears the settle, `give_up` finds no binding and fails → `opened` sets
    `SpawnFailed` → `session_overlay_spec` (`focus/overlay.rs:172`) already shows the
    spawn-failed spec for `SpawnFailed` when a stored launch failure exists (`overlay.rs:180`,
    with the update-prompt mapping at `overlay.rs:189`). The pane first shows the generic
    spawn-failed copy for at most one UI turn, until `launch_failed` arrives. Any failed launch
    has that same gap today.
  - **Decision:** `session_overlay_spec` does not change. The earlier idea (also show a stored
    failure for `Status::Ended`) is dropped: a refused restart stores a failure while the old
    session keeps running, and when that session ends later its screen would wrongly say the
    launch failed. The existing test that pins `Ended` ignoring a launch failure
    (`focus/overlay.rs:329-331`) stays as it is.

### 4. Tests (same change, `#[cfg(test)]`)

Facts about the fake host (`sessions/fake.rs`) the tests rely on:
- `exit_after_lists = Some(n)` (`fake.rs:144`, set at `475-477`, counted in `list` at
  `531-551`) is taken by the next `run_agent` only. That agent survives `n` pane list reads
  and is gone at read `n + 1`. `Some(0)` is gone at the first read.
- Reads in a watched launch whose agent is seen on the first poll: `wait_seen` takes one
  (`pane_io.rs:309`, before `seen`); `watch_window` takes one at t=0, then one every 100 ms
  (`SEEN_POLL`) until `EARLY_EXIT_WINDOW` (200 ms under `cfg(test)`), normally three. So
  `Some(1)` exits at the first watch read, deterministically. Never assert the exact number of
  watch reads; assert "at least one".
- `on_list` (`fake.rs:140`) is a once-only hook before the next read answers.
- `create` and `close` make no list read.

**Fake host additions** (`sessions/fake.rs`, with a test of their own beside
`an_agent_set_to_exit_runs_then_leaves_the_list_after_its_reads`, `fake.rs:935`):
- `on_every_list: Mutex<Option<Box<dyn Fn() + Send + Sync>>>`, run on every `list()` right after
  the `on_list` hook and before the read answers. Tests use it to record `(map.get(..).map(|b|
  b.gen), map.pending(..))` at each read.
- `exit_after_lists_queue: Mutex<VecDeque<u32>>`: each `run_agent` pops the front as its
  `exit_after_lists` before it looks at the single `exit_after_lists` setting; an empty queue
  changes nothing. This arms a chain of in-window exits.

Tests for the new behavior (all `cfg(any(windows, target_os = "macos"))` like their
neighbours, using `test_home()`, `on_transcripts(&sb)`, `runs_and_panes`, `notices`, `flags`):
- **Bind before the window ends** (`sessions/tests.rs`, beside
  `a_resumed_agent_that_exits_within_the_window_falls_back_one_step`, line 1603): launch once
  (gen 1, the stored conversation), install `on_every_list`, restart with no exit set.
  Assert the records are `(None, true)` for the `wait_seen` read, then only `(Some(2), true)`
  for every later read (at least one), and the call returns `2` with `pending` false after. In
  the same probe, call `check_quit` (via `quit_parts(&b)`) on the second read and assert the
  binding is still gen 2 afterward and `flags(&sb).get("proj", W).live` is unchanged (a pane
  mid-window is never a quit; the existing `a_pending_binding_is_not_a_quit`, line 1768,
  stays).
- **Fallback** (extend line 1603's test, `exit_after_lists = Some(1)`): with the probe, the
  first three records are exactly `(None, true)`, `(Some(2), true)`, `(None, true)`, and every
  later one is `(Some(3), true)`. `session_restart` returns `3`; `map.get` is gen 3 on pane
  `p3`; `notices` is still `[(Continued, true)]` (one notice); `flags(&sb).pane("proj", W)`
  has `generation == 3`; `stored` is unchanged.
- **The whole chain** (`tests.rs`, beside `a_resume_whose_transcript_went_falls_back_to_continue_then_fresh`,
  line 1503): `exit_after_lists_queue = [1, 1]` after the first launch, then restart. Resume
  (gen 2) and continue (gen 3) each exit in the window, fresh (gen 4, unwatched) stays.
  Assert `runs_and_panes` gives the three lines (resume, continue, fresh) on `p2`, `p3`, `p4`,
  the call returns `4`, `map.get` is gen 4, and `notices` is `[(Fresh, true)]`.
- **Give up after bind** (`sessions/moved_tests.rs`, beside
  `a_saved_agent_that_exits_early_never_becomes_another_conversation`, line 98): save
  `agent(id)` with its transcript present (`write_transcript(&sb, &dir, id, 0)`, as at line
  120), set `exit_after_lists = Some(1)`, resume. Assert `failed(resume(&b))` contains
  `did not start` and `exited at once (tried: resume <id>)`, the probe saw `(Some(1), true)`,
  `map.get` is `None`, `host.panes()` is empty, `saved(&b) == Some(agent(id))`,
  `se.flag("proj", W) == LIVE`, and `moved_waiting` lists the lane with `can_retry: true`.
- **Readers** (`tasks_tests.rs`, beside `a_shim_launched_lane_runs_its_agent_through_its_interpreter`,
  line 958, using its `shim_rig`/`shim_lane`/`node_runs`): with the lane settled, assert
  `pane_runs_agent`, `runs_agent_lane`, `session_gen`, `panes.is_live` and `panes.live_gen`
  say running. Then `session_map().set_pending(KEY, MAIN, true)` and assert they say not
  running (`false`, `None`, `Ok(None)`), `panes.write_line(..)` and `panes.write_handoff`
  paths return the `not_running` refusal (`PaneError::Refused("the agent in @proj isn't
  running")`), `State::pane_foreground` is `Foreground::Unknown`, and `live_sessions` and
  `SessionOverlay::build` leave the lane out. Then `set_pending(.., false)` and assert they
  say running again.
- **Map reads** (`sessions/map.rs` tests): `started_get` and `started_all` return a binding
  only while `pending` is false; `get` and `all` return it either way.
- **Focus pane** (`keitora-app/src/focus/tests.rs`, extending the test `Sessions` source at
  line 878 with an `AtomicBool` `pending` and a `launch_pending` override): with the pane
  running on a session-backed lane, set `pending`, end its stream (`sessions.mock.exit(&lane)`),
  settle. Assert the status is not `Ended`, `sessions.opens()` rose by one, and
  `relaunches() == 0`. A second test does the same with `pending` false and asserts
  `Status::Ended` and no extra open.
- **Pane source** (`keitora-surfaces/src/pane_source_tests.rs`, using `source()`, `bind`,
  `spawn_open`, `waiting`):
  - `launch_pending(LANE)` follows `feed.set_pending`, and is `false` for a lane without a `/`.
  - A pane attached at gen 1, then `set_pending(true)`, `restart(LANE)` and an open in its wait:
    `unbind`, then `bind` gen 2 resolves the open as attached to `t2`, `attached_gen` is
    `Some(2)`.
  - The same, but `unbind` then `set_pending(false)` fails the open with
    `create failed: no session started in alpha` and leaves `lanes()` empty.
- **Existing tests:** none needs an assertion change. `sessions/tests.rs:1603`'s test
  (extended above) and `3255` (`every_live_launch_fills_once`, whose `runs().len() == 2` at
  `3269` and fill counts do not look at generations) both keep passing, because a bind makes no
  host call and no existing assertion reads a generation after an in-window fallback.
  `watch_window`'s own test (`tests.rs:1425`) and the tests where the agent exits before it is
  seen (`1503`, `1540`, `1575`, `2508`) are unaffected (no bind happens on those paths). The
  `Sessions` test source in `focus/tests.rs` and `MockSource` need no change beyond the
  default `launch_pending`.
- The `sessions` tests are gated `cfg(any(windows, target_os = "macos"))`, so they run locally,
  not in the Linux PR gate. The `focus`, `pane_source` and `map` tests run everywhere.

### 5. Measurement

Re-run `session-start-scale-home` on the scale home (sandboxed, never the live home) and update
its entry in `tools/keitora-perf/baselines.json` (`--update-baselines`). `scale-home-resume` is
reported for information only (it has no baseline, `tools/keitora-perf/src/cli.rs:375-379`, test at
`642-648`), and its per-lane time is expected to stay about the same.

## Dependencies

None.

## Risks

- **A pane that dies just after binding** shows the agent's first output, then re-attaches to the
  fallback's pane (blank, `Attaching`, then the new pane). That is the intended trade, and the
  fallback notice says what happened.
- **Rail lag:** the rail's live dot and `SessionsChanged` still arrive at the end of the window,
  while the pane is already painted. This is no worse than today, and the overlay read in the §2
  table keeps the rail from showing the lane earlier than that.
- **Readers of a binding:** every reader outside the launch path is listed in the §2 table, with
  a decision each. A new reader added later must pick `started_get` or `get` on purpose; the doc
  comment on `SessionMap::get` says which is which.
- **Stale `Ended` after a late stream end:** if the stream's end is processed only after the
  launch settled, the pane shows the ordinary "session ended" screen rather than the launch's
  failure. Kill & Restart is offered, and the failure still reaches the user as the launch's toast.

## Open questions

None.
