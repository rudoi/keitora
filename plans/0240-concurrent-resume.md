# 0240 — Run reboot resume concurrently, with user launches ahead of it

Task #240. Branch `llm/<user>/keitora/0240-concurrent-resume`.
Findings this builds on: `plans/0237-perf-baseline-at-scale/results.md` (ranked map items 1 and 6).
Related, merged: `plans/0241-bind-before-early-exit-watch.md` (bind on seen, watch inline) and
`plans/0177-gpui-resume-recovery/` (why production resumes inline today).

Reading convention: **Decision** lines are binding. **Assumption** lines state something the
design relies on, each checked in the source at the file and line named. **Open** lines are still
to be decided. Code never carries task numbers or stage names (`AGENTS.md`). Line numbers were
checked against `50c48496` and will drift; the symbol names are the anchor. Paths without a crate
are under `crates/keitora-live/src/` (`sessions/…`, `real/…`).

## Goal

On the 62-worktree scale home a reboot resumes every lane in 30.0 s (2.4 s each, p95 2.6 s),
and a launch the person asks for during it is let in only after 32.8 s.

Two things make that so, and the measurement could not tell them apart:

1. **User launches are refused, not queued.** `admit_user` (`sessions/recovery.rs:153`) refuses
   every launch, restart and `moved_choose` unless recovery is `Healthy`. The harness probe
   retries every 250 ms (`PROBE_EVERY`, `tools/keitora-harness/src/resume_perf.rs:43`) until it
   is admitted, so `user_launch_blocked_ms` is "time until every lane is resumed".
2. **Resumes run one at a time.** The recovery machine already caps in-flight resumes at
   `resume_concurrency` (default 3), but production uses `ResumeDispatch::Inline`
   (`real/mod.rs:1682`) and `GpuiRunner` sends every resume to the one session worker
   (`WorkerLink::on_worker`, `sessions/recovery.rs:241`). Each resume holds that worker for the
   whole early-exit watch (2 s).

Inline was chosen on purpose: running resumes on the session worker serialises them with the
person's session actions (terminate, stop-all, release, shutdown), so recovery can never undo
one (`plans/0177-gpui-resume-recovery/04-gpui-recovery.md:104-110`; module doc
`sessions/recovery.rs:4-9`). This plan keeps that guarantee by other means (§3).

After this work:

- A user launch or restart while recovery is `Resuming` is admitted and runs at once.
- Resumes run up to `resume_concurrency` at a time (default raised to 6), each with its own
  early-exit watch, without any of them undoing a person's terminate, stop-all, release or quit.
- One shared poller watches the pane list for every waiting lane, so herdr calls don't grow
  with the cap.
- The active project's lanes resume first, and focusing a suspended pane promotes it mid-run.
- The perf suite measures per-lane times by lane key, so they survive concurrency.

**Judged by** `scale-home-resume` (`tools/keitora-perf/src/suites.rs:1269`):

| Metric | Today | Target |
|---|---|---|
| `resume.user_launch_blocked_ms` (boot → admitted call started) | 32,800 ms | under 500 ms |
| `resume.all_resumed_ms` | 30,000 ms | under 8 s at cap 6 (30 s ÷ 6 is 5 s; the rest is boot to `Resuming` and the last lane's tail) |
| `resume.per_lane_ms.p50 / .p95` | 2.4 / 2.6 s | no worse than 3.0 / 3.5 s at cap 6 |
| `resume.herdr_spawns_per_s` (during resume) | not counted | flat across caps 4, 6, 8 (±20%) |
| `resume.final_cap` | – | reported (equals the configured cap on a clean run) |

## Scope

**In**
- `keitora-live` sessions and recovery wiring: resumes on their own threads, user launches
  admitted while resuming, a lane claim taken early through a guard, an intent epoch with a
  checked final write, field-wise flag writes, the shared pane poller, a bounded wait for resume
  threads at shutdown, and actors that write before they close (`release`, `stop_all`; see
  Singletonize findings).
- `keitora-core` recovery: production switches to threaded dispatch; the driver drains
  outstanding resume threads before a server start or reconcile; a fallback no longer counts as
  load; a `UserTook` event drops a lane the person launched from the queue; the active project
  resumes first; `GateView` gains the queued set. The machine's cap and memory gate keep their
  meaning; the in-flight count becomes accurate as a side effect. A lock around the global
  Antigravity hook-file writes.
- `keitora-probe-counters`: a keyed stamp, a `final_cap` gauge and `Snapshot::gauge`; herdr CLI
  calls made through `Server::call_labeled` counted.
- `keitora-harness` / `keitora-perf`: per-lane pairing by key, the `alternates` check replaced,
  a tighter launch probe, a spawn-rate figure, and a seeded baseline for `scale-home-resume`.
- The `resume_concurrency` default (3 → 6) in `keitora-tasks`, and the build-plan note that
  names its section and default wrongly.
- Rewriting plan 0241's §2 table (who reads a binding from which thread) for the new threading,
  as a section of this plan (§3.6).
- Tests for all of the above.

**Out**
- A new surface call so the app tells the backend which worktree is selected at boot.
- Feeding the busy ledger (`RecoveryHandle::observe` is never called in keitora-live).
- Splitting the backend worker (ranked map item 6 beyond resume) and caching the registry
  (item 7).
- What counts as an early exit, the window's length, and the fallback ladder.
- A per-attempt resume deadline in the machine. Resumes are bounded in practice (`SEEN_CAP`
  5 s, the 2 s window, at most 3 steps, each herdr call under its own deadline); noted as a risk.
- Gating user launches on memory: today a healthy app doesn't gate them, and it won't while
  resuming either (Risks).
- Batching herdr `process-info` across panes (§8).

## Architecture (today → after)

Today:

```
recovery driver thread (herdr-recovery)                 session worker (keitora-real-sessions)
  machine.fill → Resume×cap ─► Driver::process (Inline)
                                 run_resume ── on_worker ─► resume_one (launch + 2 s watch)
                                 ◄── result ───────────────┘
                                 next Resume … (driver reads no channel until all are done)
user launch ─► admit_user: refused unless Healthy
terminate / stop_all / release / shutdown ─► session worker (never overlaps a resume)
```

After:

```
recovery driver thread                       resume threads (≤ cap, herdr-resume)
  [drain old threads] → StartServer → Reconcile
  machine.fill → Resume×cap ─► spawn_resume ─► GpuiRunner.resume ─► Sessions::resume_one
  ◄─ ResumeResult on the driver channel ───────────────────────┘     claim (map), then read
  (UserFocus / UserTook / Cancel / Death /                           epoch e + flag (flags)
   Shutdown read between results)                                    create … bind … watch
                                                                     (e, g checked each step)
                                                                     update_checked(e): write
                                                                     + clear pending, one step
                                                                     ─ stale ⇒ close, Cancelled
session worker (no longer held by resumes)
  user launch / restart / moved_choose / drive ─► admit_user (Healthy | Resuming) ─► claim
                                          ─► launch ─► commit ─► UserTook(key) to the driver
terminate / stop_all / check_quit / shutdown (worker); release (worker, backend worker,
transfer threads)
  ─► one FlagStore::update_with: bump lane epoch + field-wise write; then close settled panes

pane poller thread (one, while any lane waits)
  tick t, gen g taken ─► pane list (no lock held) ─► snapshot (t, g)
  waiters accept only t ≥ the tick after their create/bind, same g
```

## Technical design

### 1. Resumes run on their own threads

- **Decision:** `start_recovery` (`real/mod.rs:1655`) uses `ResumeDispatch::Threads`. The core
  already spawns one `herdr-resume` thread per resume (`spawn_resume`, `driver.rs:314-348`) and
  feeds the outcome back on the driver's channel. `fill` (`machine.rs:1049`) already keeps no
  more than `resume_cap` in flight.
- **Decision:** `SessionTuning` (`sessions/recovery.rs:52`) gains `dispatch: ResumeDispatch`, `Threads` by default, read by
  `start_recovery`. A test sets `Inline` only where it asserts cross-lane order.
- **Decision:** `GpuiRunner::resume` calls `Sessions::resume_one` on the calling thread, holding
  upgraded `Arc<Sessions>` and `Arc<State>` for the call only. A failed upgrade reports
  `Failed(NO_WORKER)` (`sessions/recovery.rs:269`), as today. `start_server` and `reconcile`
  stay on the session worker through `WorkerLink::on_worker`.
- **Assumption:** `run_resume` catches a panic in the runner and reports
  `Failed("resume panicked")` in both dispatch modes (`driver.rs:387-404`). No new panic
  handling in `GpuiRunner`; the claim guard (§2) clears `pending` on unwind.
- **Assumption:** with threaded dispatch the driver reads its channel between results, so
  `UserFocus`, `Cancel`, `TransferLock`, `Death` and `Shutdown` are handled mid-run (today they
  wait for the run, `Driver::process`, `driver.rs:214`). The in-flight set now matches the
  resumes actually running, so the memory gate (`machine.rs:1089-1090`) and `admit_session`
  (`sessions/recovery.rs:163`) read an accurate count.
- **Assumption:** late, out-of-order and stale-generation results are dropped by generation,
  key and attempt (`machine.rs:1155-1166`).
- **Decision:** the doc comments that state the old rule are rewritten: the
  `sessions/recovery.rs` module doc (lines 1-14), `GpuiRunner`'s (`sessions/recovery.rs:334`),
  `start_recovery`'s, `admit_user`'s, and the "Refused while recovery runs" docs on
  `session_launch` and `session_restart` (`real/surface/sessions.rs:78`, `87-88`) and on
  `moved_choose`.

### 2. One lane claim, taken early, released by a guard

- **Decision:** the types, in `sessions/map.rs`:

  ```rust
  pub(crate) enum ClaimFor { Launch, Resume }
  pub(crate) enum Holder { Launch, Resume { generation: Generation } }
  pub(crate) enum Lost { Pending(Holder), Bound }
  pub(crate) struct Claim { map: SessionMap, key: String, wt: String, holder: Holder, done: bool }

  impl SessionMap {
      pub(crate) fn try_claim(&self, key: &str, wt: &str, why: ClaimFor, holder: Holder)
          -> Result<Claim, Lost>;
  }
  impl Claim {
      /// Clear `pending` for a committed claim; called only from `update_checked`'s `after`.
      pub(crate) fn settle(&mut self);
  }
  ```

  The map's `pending` set becomes `pending: HashMap<(String, String), Holder>`, under the
  map's one lock. `try_claim` checks and inserts in one lock hold:
  - `ClaimFor::Launch` (user launch, restart, drive relaunch and launch, `moved_choose`):
    succeeds when the lane is not `pending`. A bound lane is fine: a restart or relaunch
    replaces its pane (`close_old`, `sessions/mod.rs:1077`). It never returns `Lost::Bound`.
  - `ClaimFor::Resume`: succeeds only when the lane is neither `pending` nor bound (raw
    binding), so a resume never touches a lane the person started.
  - `Holder` says who holds a claim, for a losing claimer and for logs. A resume's holder
    carries the generation it was given.
- **Decision:** `Claim` is a guard. `Drop` with `done == false` removes the lane from `pending`
  and tells subscribers (as `set_pending(false)` does today), so every early return and an
  unwinding panic release the lane. `settle` does the same and sets `done`. It replaces
  `set_pending(true)` (`sessions/mod.rs:1182`) and the clears at `sessions/mod.rs:1184` and
  `1559`. `set_pending` becomes `#[cfg(test)]` (map tests and the feed rig), inserting
  `Holder::Launch`.
- **Assumption:** claims are exclusive per lane and `map.clear()` leaves `pending` alone
  (`sessions/map.rs:253-259`), so an old guard can never clear a newer claim's `pending`.
- **Decision:** what a launch carries once it holds the lane:

  ```rust
  pub(crate) struct LaneHold { claim: Claim, epoch: Epoch, generation: Option<Generation> }
  impl LaneHold {
      /// Why the launch must stop now: an actor's bump (`Stop::Actor(why)`) or, for a
      /// resume, a moved generation (`Stop::Generation`). Lock-free.
      fn stale(&self, se: &Sessions) -> Option<Stop>;
  }
  ```

  `launch_target` gains a last parameter `hold: Option<LaneHold>`. `None`: it takes a
  `ClaimFor::Launch` claim with `Holder::Launch` right after `require_up`
  (`sessions/mod.rs:1156`). `Some`: the caller (`resume_current`) already holds a
  `ClaimFor::Resume` claim.
- **Decision:** only after the claim, in one `FlagStore::read_lane` call (§3), a launch reads the
  lane's intent epoch, its flag and its `SavedLaunch`. All of today's earlier reads move after
  the claim: the flag (`sessions/mod.rs:1158`), `observe_claude`, the stored-id clear on a fresh
  launch (`sessions/mod.rs:1217-1219`), hook filling, `resume_current`'s flag read
  (`sessions/mod.rs:785`) and `SavedLaunch` read (`sessions/mod.rs:796`), and `moved_choose`'s
  flag and `SavedLaunch` reads (`sessions/moved.rs:153-154`). A launch that loses the claim has
  changed nothing.
- **Decision:** `resume_current` becomes: target → `try_claim(Resume, Holder::Resume
  {generation})` → `read_lane` → `terminated || !live` returns `Cancelled` (dropping the claim)
  → transfer hold check → `SavedLaunch` path (`resume_moved`, which passes the hold on through
  `launch_moved`) or `launch_target(.., Some(hold))`.
- **Decision:** a resume whose claim is lost to `Lost::Pending(_)` does not report
  `AlreadyRunning` at once (that counts the lane settled, `machine.rs:1172-1175`, even if the
  pending launch then fails, or is a straggler or a re-queued attempt). It waits for the lane to
  settle: it polls `map.pending(key, wt)` every `SEEN_POLL` (100 ms, `sessions/pane_io.rs:42`),
  bounded at `LOST_CLAIM_WAIT = 3 * (SEEN_CAP + EARLY_EXIT_WINDOW)` (21 s in production, 3 × (5 s
  + 2 s); `sessions/pane_io.rs:41`, `47-51`), a new constant beside them in `pane_io.rs`. If the
  generation moves during the wait it returns `None` (stale, dropped by the machine). When the
  lane is no longer pending, or at the bound, it calls `try_claim` once more:
  - `Lost::Bound` → `AlreadyRunning` (someone else's launch stuck);
  - claimed → it launches as usual;
  - `Lost::Pending(_)` → `Failed("{wt} is still starting")`, which is not settled.
  A resume whose first `try_claim` returns `Lost::Bound` reports `AlreadyRunning` at once, as
  today.
- **Decision:** a user launch whose claim is lost is refused with
  `BackendError::Unavailable(format!("{RECOVERING}: @{wt} is being resumed"))` when the holder
  is a resume (`RECOVERING`, `sessions/recovery.rs:43`), and
  `BackendError::Unavailable(format!("@{wt} is already starting"))` when it is a launch.
  **Assumption:** the pane retry rule is keyed on `PaneRecovery`, not on text
  (`after_recovering_refusal`, `crates/keitora-terminal/src/pane_status.rs:147`, which has no
  production caller), so the wording does not drive it; the only text matcher is the harness's
  `probe_outcome` (`resume_perf.rs:73`), which looks for `RECOVERING` and so keeps retrying.
- **Assumption:** every `ClaimFor::Launch` caller runs on the session worker: `session_launch`,
  `session_restart` and `moved_choose` through `session_job` / `moved_choose`
  (`real/exec.rs:300`, `329-340`), and drive relaunches and launches through the drive runner,
  which hands its jobs to the session worker (`real/exec.rs:133-141`; `drive_serve.rs:451`,
  `508`, `587`). So a `Launch` claim loses only to a resume, and the "already starting" text is
  a guard, not an expected path.
- **Decision:** `moved_choose`'s pre-check (`sessions/moved.rs:160`) becomes the claim; its
  "already runs" refusal is given for `Lost::Bound`, which a `Launch` claim never returns, so
  `moved_choose` checks the raw binding after claiming and refuses with today's text if bound.
- **Decision:** the transfer hold (`s.holds.held`) is checked after the claim (today
  `resume_current` checks it at `sessions/mod.rs:792`, `moved_choose` at `sessions/moved.rs:163`,
  both before the claim).
- **Assumption:** the transfer's handoff inject (`flows/transfer.rs:426`) types into an existing
  pane and never binds or claims, so it takes no claim.

### 3. An intent epoch kept with the flags, and a checked commit

The race this closes: a resume thread reads the flag as live, the person terminates the lane
(`terminate` finds no binding to close because a pending lane is hidden from `map.get`,
`sessions/mod.rs:1754`), and the resume then launches and writes `live:true` over it. The same
holds for `stop_all` (`sessions/mod.rs:1792`), `release` (`sessions/mod.rs:1699`) and
`release_project` (`sessions/mod.rs:1775`), `check_quit` (`sessions/mod.rs:1609`) and `shutdown`
(`sessions/mod.rs:1821`). `release` runs on three kinds of thread: the session worker (agent
update's `stop_session`, `real/surface/agent_updates.rs:85`), the backend worker
(`release_project` from `real/surface/projects.rs:118`; `set_worktrees`,
`real/surface/setup.rs:130`) and transfer threads (`SessionPanes::kill`,
`sessions/pane_io.rs:596-606`).

The first round put the epoch in `SessionMap` and bumped it before acting. Round 2 showed that
leaves two gaps: the commit's check and its flag write are not one step, so an actor's write can
land between them and be overwritten; and a claim taken between an actor's bump and its write
records the bumped epoch and reads a still-live flag. So the epoch lives with the flags.

- **Decision:** the types, in `sessions/flags.rs`:

  ```rust
  struct FlagsInner { flags: SessionFlags, lanes: HashMap<(String, String), Arc<LaneIntent>> }
  struct LaneIntent { epoch: AtomicU64, why: AtomicU8 }   // never written to disk
  pub(crate) enum Why { Terminate, StopAll, Release, Quit, Shutdown }
  pub(crate) struct Epoch { cell: Arc<LaneIntent>, seen: u64 }
  pub(crate) struct LaneRead { pub flag: Flag, pub launch: Option<SavedLaunch>, pub epoch: Epoch }
  pub(crate) enum Checked { Written, Stale(Stop) }
  pub(crate) struct Intent<'a> { /* borrows FlagsInner::lanes */ }

  impl FlagStore {
      /// Under the flag lock: the lane's flag, saved launch and intent epoch (creating the
      /// lane's intent entry at 0 if it has none).
      pub(crate) fn read_lane(&self, key: &str, wt: &str) -> LaneRead;
      /// Today's `update`, with the lane intents beside the flags.
      pub(crate) fn update_with(&self, f: impl FnOnce(&mut SessionFlags, &mut Intent))
          -> Result<(), String>;
      /// Bump every lane intent without a file write (shutdown).
      pub(crate) fn bump_all(&self, why: Why);
      pub(crate) fn update_checked(
          &self,
          epoch: &Epoch,
          still: impl FnOnce() -> bool,
          write: impl FnOnce(&mut SessionFlags),
          after: impl FnOnce(),
      ) -> Result<Checked, String>;
  }
  impl Epoch {
      /// The action that bumped this lane since `seen`, if any: one atomic load.
      pub(crate) fn stale(&self) -> Option<Why>;
  }
  impl Intent<'_> {
      pub(crate) fn bump(&mut self, key: &str, wt: &str, why: Why);
      pub(crate) fn bump_project(&mut self, key: &str, why: Why);
      pub(crate) fn bump_all(&mut self, why: Why);
  }
  ```

  `FlagStore::update(f)` stays, as `update_with` ignoring the intents. `Why`'s past-tense text
  is "terminated", "stopped", "released", "quit", "shut down".
- **Decision:** a bump is `why.store(..)` then `epoch.fetch_add(1)`, both `SeqCst`, done at once
  inside the closure. It stands even if the file write then fails: the actor meant to stop the
  lane either way. `bump_project` and `bump_all` bump only lanes that have an intent entry; a
  lane with none has never been read by a launch, so no claim on it is in flight.
- **Decision:** "lock-free epoch read" means `Epoch::stale`: one atomic load of the lane's
  `epoch` compared with `seen`, with no lock taken. It is the step-boundary check. The check at
  commit is made again under the flag lock by `update_checked`.
- **Decision:** every actor bumps **inside its own `update_with` closure**, in the same step as
  its flag write, so bump and write are atomic to every other flag user. The actors' writes
  become field-wise inside the closure: `release` and `check_quit` read the flag outside the
  closure today (`sessions/mod.rs:1701`, `1640`) and stop doing so.
  - `terminate`: bump (`Terminate`), `terminated:true, live:false`.
  - `stop_all`: `bump_all(StopAll)` and clear `live` and `pane` for every flag entry (as
    `sessions/mod.rs:1804-1809` does).
  - `release`: bump (`Release`), clear `live`.
  - `release_project`: one write: `bump_project(key, Release)` and clear `live` for every flag
    entry of that project key; then the closes (below). It no longer loops over `map.all()`
    (`sessions/mod.rs:1777`), which leaves out pending lanes.
  - `check_quit`: bump (`Quit`) with its `live:false` write.
  - `shutdown`: `FlagStore::bump_all(Shutdown)`, no file write (the flags stay for the next
    start). It also bumps the generation, and `stopped()` refuses new launches through
    `require_up` (`sessions/mod.rs:1821-1836`); the first round's "shut" mark is dropped.
- **Decision:** every actor writes first and closes after. `terminate` already does
  (`sessions/mod.rs:1736` then `1754`). `release`, `release_project` and `stop_all` change to
  match (Singletonize finding F1): the close looks up the settled binding (`map.get` /
  `map.all`) only after the bump, so it closes a pane committed before the bump, and a launch
  still pending at the bump goes stale.
- **Decision:** a launch commits through `update_checked(epoch, still, write, after)`:
  1. Under the flag lock, `epoch.stale()` must be `None` and `still()` must be true (for a
     resume `still` is `generation == se.generation()`; for a launch it is `|| true`).
  2. Pass → apply `write` (the field-wise final write: `live:true`, `SavedPane`, clearing
     `SavedLaunch`), write the file, and then, **still under the flag lock**, run `after`, which
     is `claim.settle()` (clearing `pending` under the map lock). Return `Written`.
  3. Fail → write nothing, run nothing, return `Stale(Stop::Actor(why))` or
     `Stale(Stop::Generation)`.
  So any actor runs either wholly before the commit (and the commit sees its bump) or wholly
  after it (and finds the lane bound and not pending, so its settled `map.get` closes it).
- **Decision:** a final write that fails (`Err` from the file write) keeps today's behaviour:
  the pane stays bound, the error is returned, and the claim guard clears `pending` on return
  (finding F5).
- **Assumption:** a generation bump is not taken under the flag lock, so `still()` is not atomic
  with it. That is safe because every bump that matters precedes its `map.clear()`
  (`recovery_start` and `server_gone` after this change, §4; `shutdown`,
  `sessions/mod.rs:1824-1830`): a resume that passes `still()` just before a bump commits a
  binding that the following clear removes, and recovery's next run re-reads the flag. `boot`
  clears then bumps (`sessions/mod.rs:541-542`) but runs once, from `Exec::build`
  (`real/exec.rs:144`), before recovery starts; `release_hold` clears then bumps
  (`sessions/hold.rs:114-115`) but no resume runs while held (`sessions/mod.rs:756`).
- **Decision:** lock order is flags → map, and the commit takes neither the server lock nor
  any other lock inside them. **Assumption:** nothing takes the flag lock while holding the map
  lock: the overlay works from a cloned `SessionFlags` (`sessions/overlay.rs:42-62`), `take_back`
  (`sessions/mod.rs:638-712`) and `moved_write` (`sessions/moved.rs:245-308`) closures don't
  touch the map, and the existing server → map nesting (`view_of`, `sessions/mod.rs:954`)
  doesn't touch flags.
- **Decision:** the map lock is never held across a file write: the UI's pane source reads the
  map directly (`get_raw`, `pending`, `subscribe`, `sessions/map.rs:263-280`). Only `after`'s
  short `pending` clear runs under it.
- **Decision:** the launch's first flag write (`launch_steps`, `sessions/mod.rs:1439-1448`, today
  `Flag{terminated:false, ..flag}` with no check) changes:
  - a resume skips it (a resume reaches it only with `!terminated` and `live`, so it is a
    no-op);
  - a user or drive launch makes it through `update_checked` with `still = || true`, field-wise
    `terminated:false`, and `after` doing nothing, so a terminate between the claim and that
    write is never erased. `Stale` there takes the abort path.
- **Decision:** where the step-boundary checks live. `LaneHold::stale` is called in
  `launch_steps` and the functions it calls, at exactly these points:
  1. before each `host.create` (`sessions/mod.rs:1473`, once per fallback step);
  2. before `close_old` (`sessions/mod.rs:1477`);
  3. on every `wait_seen` tick and every early-exit watch tick, through a
     `still: &dyn Fn() -> bool` argument added to `wait_seen` (`sessions/pane_io.rs:300`) and
     `watch_window` (`sessions/pane_io.rs:328`); `wait_seen` gains `Seen::Stopped` and
     `watch_window` returns `enum Watch { Stayed, Gone, Stopped }`;
  4. right after bind (`bind_and_watch`, `sessions/mod.rs:1348`);
  5. at commit, under the flag lock (`update_checked`).
  A stale check takes the abort path at once, so the pane goes within one poll tick (100 ms)
  rather than after the 2 s watch. Actors don't close a pending lane's panes themselves and
  don't wait.
- **Decision:** the abort path closes exactly what the launch is responsible for:
  - its own new pane, whether bound yet or not;
  - for a `ClaimFor::Launch` restart that has not reached `close_old`, the lane's old raw
    binding too, since the actor that won wanted the lane stopped (a `release` of a lane
    mid-restart left the old pane to the launch);
  - it unbinds only a binding whose pane it closed (`unbind` is by key, `sessions/map.rs:243`,
    so it checks the raw binding's pane id first);
  - then drops the claim (clearing `pending`) and returns `Cancelled` (resume) or, for a user
    or drive launch, `BackendError::Unavailable(format!("@{wt} was {why} while it started"))`
    (for `Stop::Generation`, which only a resume sees, there is no text).
- **Decision:** the first round's `unbind_if` is dropped. `check_quit` already acts only on
  bound, non-pending lanes and re-checks the binding generation and server epoch
  (`sessions/mod.rs:1614-1638`); a resume claim requires no binding, and the epoch covers a
  launch finishing after it.

#### 3.6 Who reads a binding from which thread (replaces 0241 §2's table)

Threads: **SW** session worker (`keitora-real-sessions`); **BW** backend worker; **RT** resume
threads (`herdr-resume`); **TT** transfer threads; **XW** the exit-watch thread
(`keitora-real-sessions-exit`); **UI** the app's pane source; **PP** the pane poller; **claimer**
whichever SW or RT thread holds the lane's claim. Every row was checked against the source at the
line given. Rows marked † are 0241 §2 rows, restated.

Session map (`sessions/map.rs`, one mutex; `tell` never calls out under it, `map.rs:140-144`):

| Call | Site | Thread after | Locks | Relies on | Verdict |
|---|---|---|---|---|---|
| `try_claim` (new) | `launch_target`, `resume_current`, the lost-claim re-claim | SW (Launch), RT (Resume) | map | check + insert in one hold | safe |
| `Claim` drop | every early return, unwind | claimer | map | only this claim's `pending` entry exists | safe |
| `Claim::settle` | `update_checked`'s `after` | claimer | flags → map | lock order flags → map | safe |
| `bind_as` (`map.rs:180`) | `bind_pane` (`mod.rs:1335`) | claimer | map | lane is pending, so settled readers don't see it until commit | safe |
| `unbind` (`map.rs:243`) | `close_binding` (`mod.rs:1081-1087`) via `close` | actor (SW, BW, TT) | map | `close` passes the settled binding; a pending lane is skipped | safe after F1 |
| `unbind` | `close_binding` via `close_old` (`mod.rs:1077`), gone path (`mod.rs:1363`), `close_failed` (`mod.rs:1416`), abort | claimer | map | the claimer owns the lane; abort checks the pane id | safe |
| `unbind` | `check_quit` (`mod.rs:1639`) | SW (queued by `quit_hook`, `real/mod.rs:1549`; `real/exec.rs:193`) | map | bound, not pending, same binding gen (`mod.rs:1618`, `1636`); Launch claims run on SW too; a Resume claim refuses a bound lane; a Resume claim taken after the unbind reads the flag after or before the bump-carrying write and is cancelled or stale | safe |
| `adopt` (`map.rs:215`) | `take_back` (`mod.rs:692`) | SW, during reconcile | map | drain before reconcile (§4); stragglers past it carry an old generation; Launch claims run on SW | safe |
| `clear` (`map.rs:253`) | `boot` (`mod.rs:541`) | SW | map | runs before recovery starts | safe |
| `clear` | `recovery_start` (`mod.rs:600`, `604`) | SW | map | bumps the generation first (new, §4) | safe after change |
| `clear` | `server_gone` (`mod.rs:849`) | XW | map | bumps before clearing (new, §4) | safe after change |
| `clear` | `shutdown` (`mod.rs:1830`), `release_hold` (`hold.rs:114`) | SW | map | generation bumped first (`mod.rs:1824`); no resume while held | safe |
| `settled` (tell only, `map.rs:162`) | `mod.rs:803`, `1131`, `1137`; `moved.rs:93`, `181` | claimer | map | notification only | safe |
| `get` (settled, `map.rs:77`) † | `close` (`mod.rs:1072`) from `terminate` (`mod.rs:1754`, SW) | SW | map | terminate writes first (`mod.rs:1736`) | safe |
| `get` † | `close` from `release` (`mod.rs:1700`) | SW, BW, TT | map | today it closes before writing → write first (F1) | **unsafe today, fixed** |
| `all` (`map.rs:93`) † | `release_project` (`mod.rs:1777`) | BW | map | leaves out pending lanes → flag-store bump, then close | **unsafe today, fixed** |
| `all` † | `stop_all` (`mod.rs:1798`) | SW | map | today it closes before writing → write first (F1) | **unsafe today, fixed** |
| `all`, `pending` | `check_quit` (`mod.rs:1614-1619`) | SW | map | skips pending lanes | safe |
| `get` † | `resume_current` check (`mod.rs:789`) | RT | – | replaced by `try_claim` | removed |
| `get`, `pending` † | `moved_choose` pre-check (`moved.rs:160`) | SW | – | replaced by `try_claim` | removed |
| `get` † | `moved_result` (`moved.rs:106`), `moved_waiting` (`moved.rs:126`) | SW, BW | map, flags (separately) | display only; a pending lane shows as not yet running | safe |
| `get_raw` (`map.rs:82`) † | `close_old` (`mod.rs:1078`), `SavedPane` read (`mod.rs:1538`), `watch_prompt` (`mod.rs:1572`) | claimer | map | the claimer owns the lane | safe |
| `get_raw` † | `close_failed` (`mod.rs:1404-1428`) | claimer | map | own pane | safe |
| `all` † | `view_of` (`mod.rs:954`), `daemon_info` / `hints` (`mod.rs:946-991`) | BW, SW | server → map | count only; never touches flags | safe |
| `get` † | `SessionOverlay::build` (`sessions/overlay.rs:42-62`) | BW | flags (clone), then map | cloned flags; no nesting | safe |
| `get` † | `SessionPanes::binding` (`pane_io.rs:462`), `live_gen` (`pane_io.rs:592`), `kill` (`pane_io.rs:596-606`) | TT | map | a pending lane is not running yet; `kill` goes through `release` (F1) | safe |
| `get` † | `SessionReader::read` (`pane_io.rs:651-661`) | TT | map | uses the settled `get` (0241 said raw; the code took settled) | safe |
| `get` † | `State::session_gen` (`real/mod.rs:1115`); callers `drive_live.rs:124`, `drive_serve.rs:516`, `592`, `tasks.rs:417`, `462`, `agent_update.rs:322` | SW, BW | map | settled; a pending lane has no generation yet | safe |
| `get` † | `pane_runs_agent` (`real/mod.rs:1122`), `pane_foreground` (`real/mod.rs:1141`) | BW | map | settled | safe |
| `all` † | `live_sessions` (`real/mod.rs:1202-1204`) | BW | map | settled | safe |
| `get` † | `turns.rs:219` | SW | map | settled | safe |
| `get_raw`, `pending`, `subscribe` † | `BindingFeed` (`map.rs:263-280`) | UI | map | never held across a file write; `subscribe` only here | safe |
| `get` † | harness `resume_perf.rs:444-451`, `session_smoke.rs:949` | harness | map | settled | safe |

Flag store (`sessions/flags.rs:181-257`, one mutex held across the atomic file write):

| Call | Site | Thread after | Relies on | Verdict |
|---|---|---|---|---|
| `read_lane` (new) | `launch_target`, `resume_current`, `moved_choose`, after the claim | claimer | read after the claim, so an actor's later write bumps the epoch read here | safe |
| `get` / `flags()` (`flags.rs:230`, `235`) | `self.flag()` in view code, `moved_waiting`, overlay | BW, SW | display only | safe |
| `update_with` + bump | `terminate`, `release`, `release_project`, `stop_all`, `check_quit` | SW, BW, TT | bump and write in one lock hold | safe |
| `bump_all` (no write) | `shutdown` | SW | generation bumped too | safe |
| `update_checked` | first write (user/drive), final write (all) | claimer | epoch + generation checked under the lock; `after` takes map inside flags | safe |
| `update` | `moved_write` (`moved.rs:245-308`) | SW, under the move hold | no launch or resume runs while held (`mod.rs:756`, `hold.rs:1-2`) | safe |
| `update` | `take_back`'s forget (`mod.rs:638-712`) | SW, reconcile | drain before reconcile | safe |
| `Epoch::stale` | step boundaries (§3) | claimer | one atomic load; re-checked under the lock at commit | safe |

Resume generation (`Sessions.generation`, `sessions/mod.rs:305`; values unique, `issued`,
`mod.rs:469-470`, so only equality is compared):

| Call | Site | Thread after | Verdict |
|---|---|---|---|
| `bump_generation` | `boot` (`mod.rs:542`), `release_hold` (`hold.rs:115`), `shutdown` (`mod.rs:1824`) | SW | safe (see the Assumption in §3) |
| `bump_generation` (new) | `recovery_start` first, `server_gone` before clear, `Exec::drop` first | SW, XW, the dropping thread | safe |
| `adopt_generation` (`mod.rs:486-491`) | reconcile | SW | safe |
| `generation()` | `resume_one` (`mod.rs:756`), `LaneHold::stale`, `update_checked`'s `still`, the lost-claim wait, `PanePoller` ticks | RT, SW, PP | safe |

### 4. Old resume threads are drained before a new run

- **Decision:** the driver tracks outstanding resume threads in a new
  `pub struct ResumeThreads` in `keitora-core/src/recovery/driver.rs`:
  `Arc<(Mutex<Vec<(u64, SessionKey)>>, Condvar)>` keyed by attempt. `controller()`
  (`driver.rs:613-634`) creates one and gives it to both the `Driver` and the
  `RecoveryHandle`. Methods: `count() -> usize`, `running_keys() -> Vec<SessionKey>`,
  `wait_idle(bound: Duration) -> bool` (waits on the condvar). `RecoveryHandle` gains
  `resume_threads(&self) -> &ResumeThreads`. `spawn_resume` (`driver.rs:317`) pushes the entry
  before spawning; a drop guard in the thread's closure removes it and notifies, whether or not
  a result is sent. (A list rather than an `AtomicUsize`, so the keys can be logged and the wait
  uses the condvar.)
- **Decision:** `Driver::execute` (`driver.rs:257-312`) calls `wait_idle(DRAIN_BOUND)`, with
  `DRAIN_BOUND = 10 s`, before running `StartServer` and `Reconcile`, and logs
  `running_keys()` if it returns false.
  **Assumption:** this cannot deadlock: the resume path never calls `on_worker` or waits on the
  driver, and `RecoveryHandle` sends without blocking (`driver.rs:441`).
- **Decision:** the generation moves the moment a new run is taken up, so a straggler past the
  bound stops at its next step check:
  - `recovery_start` bumps the generation first (today it stops, forgets and clears the map but
    never bumps; the generation only changes at reconcile, `sessions/mod.rs:486-491`,
    `597-605`). That covers a user restart, including from `Paused` (`machine.rs:659-665`).
    `adopt_generation` later stores recovery's own generation, as today.
  - `server_gone` bumps before `map.clear` (today it clears first, `sessions/mod.rs:849-852`).
  Each resume re-checks the generation before `host.create` and at commit (§3), so a straggler
  creates nothing on the new server and writes nothing.
- **Decision:** the bounded wait runs on the driver thread; a `Death` or `Shutdown` that arrives
  during it is read after it.
- **Decision:** app shutdown (`Exec::drop`, `real/exec.rs:521-543`) calls
  `sessions.bump_generation()` first, then `handle.shutdown()`, then
  `handle.resume_threads().wait_idle(3 s)`, before the backend's state is torn down. With the
  bump, stragglers abort at their next step (≤ 100 ms) instead of running for seconds.
  `recovery_settled` (`real/mod.rs:1635`) also requires `resume_threads().count() == 0`, so test
  teardown doesn't delete a home under a running resume.

### 5. User launches admitted while resuming

- **Decision:** `admit_user` admits in `Healthy` and `Resuming`, and refuses `Down`,
  `Restarting`, `Reconciling`, `AwaitHeadroom` and `Paused` (`Phase`, `machine.rs:35`).
- **Decision:** admitted user launches still run on the session worker, which no longer carries
  resumes.
- **Decision:** `Event::UserTook(SessionKey)` is added to the machine's events
  (`machine.rs:171-233`) and `RecoveryHandle::user_took(&self, key: &SessionKey)` sends it.
  `Sessions` sends it after every committed `ClaimFor::Launch` launch (user launch, restart,
  `moved_choose`, drive relaunch and launch), whatever the phase; drive relaunches skip
  `admit_user` but still send it. The machine handles it in every phase:
  - a queued or suspended entry for the key (including one `healthy_reset` re-queued,
    `machine.rs:1255-1261`) is removed and accounted as `AlreadyRunning` is
    (`machine.rs:1172-1175`), `stats.total` reduced by one;
  - the key is added to `settled` whether or not recovery owed it;
  - an in-flight key is left alone (its resume's claim lost, or will, and waits per §2);
  - then, if the phase is `Resuming`, the machine runs `pump` (`machine.rs:1039`), so removing
    the last entry still ends the run (Healthy, `RecordTiming`).
  This is what lets the app show the person's pane: `pane_recovery_state_of`
  (`keitora-app/src/banners/recovery.rs:79-90`) marks every non-settled key `Recovering` while
  the phase isn't Healthy, and `next_pane_status` (`keitora-terminal/src/pane_status.rs:83-89`,
  `122-129`) then blocks input on it, Running included. Without `UserTook` settling it, a pane
  launched during resume would sit behind "recovering" until the run ends.
- **Decision:** `GateView` (`driver.rs:133-137`) gains `queued: HashSet<SessionKey>` (entries
  `Queued` or `Suspended`), filled from a new machine accessor beside `settled` / `inflight`
  (`machine.rs:1566-1571`) and published by `Driver::publish` (`driver.rs:240-254`).
  `admit_session` (`sessions/recovery.rs:163`) replaces its `Resuming if inflight` arm with
  `Phase::Resuming if !view.queued.contains(key) => Ok(())`, so a person can close a pane they
  launched during `Resuming` (today `terminate` writes the flag, then the close is refused,
  `sessions/mod.rs:1754-1755`). The test helper `view()` (`sessions/recovery.rs:374`) gains the
  field.
- **Decision:** the tests that pin the refusal are rewritten:
  `while_recovery_resumes_restarts_and_launches_are_refused` (`sessions/tests.rs:2877`, gated to
  Windows and macOS; its `daemon_restart` arm stays refused) and
  `a_user_launch_is_admitted_only_while_healthy` (`sessions/recovery.rs:400`). An app-level test
  (`keitora-app` banners/recovery tests, on `pane_recovery_state_of`) shows a pane launched
  during `Resuming` is not `Recovering` once `UserTook` settles it.

### 6. A fallback is not load

- **Decision:** `resume_current` no longer reports `load_related` for a launch that fell back
  (`sessions/mod.rs:801`). An agent that did not start at all still does
  (`sessions/mod.rs:806`). The machine's response to a load-related result (cap to 1, stagger,
  `machine.rs:1191-1197`) is unchanged.
- **Decision:** production installs `NoopRecorder` (`real/mod.rs:1669`), so `RecordTiming`
  records nothing today. `Gauge` (`keitora-probe-counters/src/lib.rs:126-132`) gains
  `RecoveryFinalCap => "recovery_final_cap"`; the driver's `RecordTiming` arm
  (`driver.rs:300-310`) calls `set_max` on it with `final_cap`. `Snapshot` gains
  `gauge(&self, name: &str) -> Option<u64>` beside `counter` (`lib.rs:334-343`). The harness
  reads `keitora_app::harness::counters::snapshot().gauge("recovery_final_cap")` after the run
  and reports it as `resume.final_cap`; each boot is its own process, so one episode is read.
  The session and failed counts get no gauge (`failed` is already reported from the snapshot).

### 7. Shared state a launch reaches

- **Decision:** one process-wide `static AGY_FILES: Mutex<()>` in
  `keitora-core/src/hooks/fill.rs`, taken inside each read-merge-write of the global Antigravity
  files: `fill_agy_file` (`fill.rs:379-395`), `apply_trust_all_at`
  (`keitora-core/src/hooks/trust.rs:136-156`) and `apply_hooks_at`
  (`keitora-core/src/hooks/antigravity.rs:128`), each separately, never nested. So every writer
  takes it: launches (`fill_hooks` → `fill_for_launch`, `hooks.rs:358-395` →
  `fill_worktree_hooks`, `fill.rs:307-358`), the hook writer thread's `run_pass`
  (`hooks.rs:208-282`), `fill_one` (`hooks.rs:292-330`, health repairs) and `rewrite_with`
  (`hooks.rs:495`). It costs milliseconds against a 2 s watch.
- **Decision:** the walk below is complete for `launch_target` → `launch_steps` → `run_agent`
  → bind / watch → commit, and for `resume_one` / `resume_current`, `resume_moved` /
  `launch_moved`, `moved_choose`, `launch_as` / `launch_agent`. Every row is safe with up to
  `resume_concurrency` resume threads plus the session worker, or fixed by this plan.

| Step | Shared thing read / written | Verdict |
|---|---|---|
| `target`, `config_by_key`, `load` (`real/mod.rs:937`, `1369`) | registry file, read only | safe |
| `require_up`, `connected` | server mutex, read | safe |
| `live_agent_launch`, `no_agent_shell` | host settings, read | safe |
| `agent_for` (`mod.rs:1202-1233`), `exact_agent` (`moved.rs:322`) | launcher `exe_for` / discover (`real/mod.rs:590-602`), read only; resume store (`resume.rs:42`, one connection behind a mutex; `observe_claude` reads transcripts outside it; one row per lane) | safe; moved after the claim (§2) |
| `fill_hooks` (`mod.rs:1265`) | per-worktree hook files under the lane's own worktree; global Antigravity trust and hooks files | per-worktree safe (Assumption below); global fixed by `AGY_FILES` |
| first flag write (`mod.rs:1439-1448`) | flag store | changed (§3) |
| `request_store_for_write` (`mod.rs:1461` → `tasks.rs:177` → `request_store_at`, `tasks.rs:111-118`) | the project's task DB, a fresh `LocalStore` per launch | safe (busy timeout below) |
| `host.create` / `run_agent` (`server/lifecycle.rs:2197-2300`, `2308`) | `running` lock in `checked()` (`lifecycle.rs:1904`), owned / live-pane mutexes, the live gate (read only; `last_exclusive` is test-only) | safe; a serialisation point (Risks) |
| `close_old` (`mod.rs:1077`) | map (own claim), `host.close` | safe |
| `reset_hook` (`mod.rs:1593-1601`) | task DB: `active_task_id` then `session_upsert` of the lane's own row, two autocommit statements | safe |
| `note_launch` (`mod.rs:384`) | `launches` mutex, leaf | safe |
| `wait_seen` / `watch_window` | pane poller (§8), `process_info` per pane | safe |
| `bind_pane` | map (§3.6) | safe |
| final write | flag store, `update_checked` | changed (§3) |
| `watch_prompt` (`mod.rs:1571-1582`) | its own thread; reads the settled `session_gen` of its lane | safe |
| events | `State::send`, a channel | safe |
| stamps | `SinkCell` holding a `fn` pointer | safe |
| generation counters | `Sessions.generation` / `issued` atomics; binding generation under the map lock | safe |

- **Assumption:** per-worktree hook files of two lanes are distinct, because two lanes of one
  launch set have distinct worktree directories and `target` refuses a name two registered
  projects both resolve to.
- **Assumption:** the task DB's busy timeout covers up to 6 openers at once.
  `open_existing_conn` sets 3000 ms (`BUSY_TIMEOUT`, `keitora-tasks/src/existing.rs:29`) at
  `existing.rs:135`, before any schema read. `LocalStore::open` (`local_store.rs:160-172`)
  opens through `open_conn` (`sqlite_backend.rs:35-63`); rusqlite 0.32.1 (`Cargo.lock:7195`)
  sets a 5000 ms busy timeout on open, so the `PRAGMA journal_mode=WAL` that runs before the
  explicit `busy_timeout=3000` (`sqlite_backend.rs:58-60`) already waits; `init_schema`
  (`local_store.rs:164`) then runs under 3000 ms. Each lock is held for milliseconds, and no
  launch statement upgrades a read transaction to a write.

### 8. One shared pane poller

- **Decision:** the API, in `sessions/pane_io.rs`:

  ```rust
  pub(crate) struct PanePoller { host: Arc<dyn SessionHost>, generation: Arc<AtomicU64>,
                                 state: Mutex<PollState>, cv: Condvar }
  struct PollState { next_tick: u64, waiters: usize, running: bool,
                     last: Option<(u64, u64, Result<Vec<String>, ()>)> }  // (t, g, pane ids)
  pub(crate) enum Listed { Present, Gone, Unknown, Timeout }
  pub(crate) struct Waiter { poller: Arc<PanePoller>, pane: String, need: u64, generation: u64 }

  impl PanePoller {
      pub(crate) fn new(host: Arc<dyn SessionHost>, generation: Arc<AtomicU64>) -> Arc<PanePoller>;
      pub(crate) fn watch(self: &Arc<Self>, pane: &str) -> Waiter;
  }
  impl Waiter {
      /// The next fresh snapshot's word on this pane, waiting no later than `until`.
      pub(crate) fn next(&mut self, until: Instant) -> Listed;
  }
  ```

  `Sessions.generation` (`sessions/mod.rs:305`) becomes `Arc<AtomicU64>` so the poller can read
  it. One `PanePoller` per `Sessions`, over its single host (`sessions/mod.rs:289`).
- **Decision:** the thread (`keitora-pane-poller`) is started by the first `watch` when none
  runs, and exits at the top of a tick when `waiters == 0`. Each tick it:
  1. under the state lock takes `t = next_tick`, increments `next_tick`, and reads the server
     generation `g`, **before** calling `host.list()`;
  2. calls `host.list()` holding no lock (test hooks call `check_quit` from inside a list read,
     `sessions/tests.rs:1645-1700`);
  3. stores `last = (t, g, result)` and notifies the condvar.
  Ticks are `SEEN_POLL` (100 ms) apart.
- **Decision:** `watch` records `need = next_tick` at registration, so it is called right after
  `host.create` returns (and again after bind, for the watch). `Waiter::next` accepts only a
  snapshot with `t ≥ need` and `g` equal to its own generation, skipping others; after each
  accepted snapshot it sets `need = t + 1`. So a list that started before the pane existed can
  never say it is gone. `wait_seen`'s first "still listed" look (`pane_io.rs:309`) and
  `watch_window`'s (`pane_io.rs:331`) wait at most one tick for that first fresh snapshot.
  Dropping a `Waiter` decrements `waiters`.
- **Decision:** an unreadable list (`Err`) is `Listed::Unknown`, which stays "unknown, go on"
  (`pane_io.rs:325-340`), now for every waiter at once.
- **Decision:** user and drive launches use the poller too (one code path in `pane_io`).
  `wait_runs` (`pane_io.rs:321`) keeps its host-less path. `check_quit` and `close_failed` keep
  their own `host.list()` calls.
- **Decision:** `process_info` stays per pane during the seen phase (`PaneIo::processes` takes
  one pane, `pane_io.rs:101`; the phase is short).
- **Decision (Open question resolved):** batching herdr's `process-info` across panes is out of
  scope; per pane stays. Keitora's allowlist accepts one pane per call
  (`["pane","process-info","--pane",pane]`, `server/lifecycle.rs:791-793`), every caller asks for
  one pane (`keitora-core/src/perf/mod.rs:168`, `perf/roots.rs:281`, `pane_io.rs:101`), the
  herdr source is not in this repo (the fork is pinned in `scripts/herdr-fork.json`), and the
  targets don't need it.
- **Decision:** `Server::call_labeled` (`server/lifecycle.rs:1922`) counts each CLI call in
  `Counter::HerdrSpawn`, so `counters.herdr_spawns` sees `pane list`, `process_info`, create,
  run-agent and close. Today only `RealRunner::run` counts (`server/herdr.rs:495`), and
  `call_labeled` goes through `RealServerOps::run` (`lifecycle.rs:2621-2627`), not through it,
  so nothing is counted twice.
- **Decision:** the fake host's per-lane controls replace the global ones
  (`sessions/fake.rs:65-152`): `exit_after_lists_in: Mutex<BTreeMap<PathBuf, u32>>` (exit the
  lane whose create ran in that directory after N fresh ticks) and
  `hold_create_in: Mutex<BTreeMap<PathBuf, Receiver<()>>>` (hold that lane's create until sent).
  `exit_after_lists(_queue)` callers move to them. Tests that assert exact `"list"` call logs or
  counts (`sessions/tests.rs:331`, `531`, `592`, `1757`, `1775`) drop `"list"` entries before
  comparing.

### 9. The active project resumes first

- **Decision:** `Sessions::reconcile` stable-sorts `to_resume` by `k.project != active`, with
  `active` from `active_config(&s.view, &user)` (`real/mod.rs:1783`; it reads
  `active_project()`, `real/mod.rs:1784`), applied after `owed_keys`' sort and dedup
  (`sessions/mod.rs:735-736`). `build_queue` (`machine.rs:976-1011`) keeps busy-at-death, then
  most recently busy, and replaces its final name sort (`machine.rs:994-1001`) with a stable
  sort that keeps input order. `ReconcileOutcome` doesn't change.
- **Assumption:** the focus pane's `RecoveryFocus` (`keitora-app/src/focus/pane.rs:880-892` →
  `handle.focus` → `Event::UserFocus` → `machine.promote`, `machine.rs:1276`) moves a suspended
  lane to the front, and with threaded dispatch it does so mid-run. `promote` ignores an
  in-flight key (`machine.rs:1291`).

### 10. Keyed stamps and the resume suite

- **Decision:** `keitora-probe-counters::stamps` gains `pub type KeyedSink = fn(&'static str,
  &str)`, `stamp_keyed(name: &'static str, key: &str)` and `set_keyed_sink(KeyedSink)`, a
  second `SinkCell` slot. Without a keyed sink, a keyed stamp goes to the plain sink by name.
  The `record`-feature thread-local observer gets the name only. The re-export in
  `keitora-app/src/harness.rs:135-136` adds `stamp_keyed`, `set_keyed_sink` and `KeyedSink`.
- **Decision:** `resume_one` stamps `resume_one_start` / `resume_one_done` keyed by
  `project/worktree`, and only around a resume that won its claim and launches. Early
  `Cancelled` / `AlreadyRunning` returns are not stamped (today they make near-0 ms pairs,
  `sessions/mod.rs:759-761`, which would drag `per_lane_ms` down).
- **Decision:** the harness's keyed sink records `(name, key, Instant)`, read back by a new
  `recorded_keyed()` beside `recorded()` (`tools/keitora-harness/src/session_start.rs:83`).
  `resume_numbers` (`resume_perf.rs:139`) becomes `resume_numbers(stamps, keyed, admitted)` and
  pairs start and done per key, first in first out (a key can run twice in one boot after a
  pause):
  - `per_lane_ms`: one entry per pair.
  - `paired`: every start has a later done with the same key, nothing left over.
  - `max_overlap`: the most resumes running at once, reported.
  `resume_json` (`resume_perf.rs:194`) emits these in place of `alternates`
  (`ResumeNumbers`, `resume_perf.rs:122-135`).
- **Decision:** the suite's `Check::Eq("resume.alternates", true)` (`suites.rs:1285`) becomes
  `Check::Eq("resume.paired", true)`. `max_overlap` is reported, not checked: a pause followed by "Resume now" re-queues in-flight entries (`machine.rs:1384-1388`) and can briefly run one key twice, so it can exceed the cap without a bug.
- **Decision:** the spawn rate: the harness reads `snapshot().counter("herdr_spawns")` when it
  first sees the phase leave `Healthy` and again when it returns to `Healthy`, and reports
  `resume.herdr_spawns_per_s` (difference over elapsed seconds), as info.
- **Decision:** the probe (`resume_perf.rs:410-414`): `PROBE_EVERY` becomes 50 ms; it records
  when the first admitted `session_launch` call *started* as `user_launch_blocked_ms`, and
  reports the call's own length as `resume.user_launch_ms`. After the admitted launch it calls
  `d.show()` and `d.attached(gen)` (`session_smoke.rs:819-831`, which waits for the shown pane
  to read `Status::Running`) and reports `resume.user_pane_running_ms` and
  `resume.user_pane_running_while_resuming` (whether the phase was still `Resuming` then), as
  info with no check.
- **Assumption:** the probe's spare lane holds no stored conversation, so its launch is fresh
  and unwatched: `spare_lane` excludes seeded lanes (`resume_perf.rs:95-105`), and a fresh launch
  is not watched (`sessions/mod.rs:1302`, `1361`). The probe asserts the launch was fresh.
- **Decision:** the test recorder is thread-local. A new `record`-feature helper,
  `with_shared_recorder<R>(body: impl FnOnce() -> R) -> (R, Vec<(&'static str, Option<String>)>)`,
  installs a process-wide collecting sink (keyed and plain) for the duration of the closure,
  serialised by a test lock. Concurrency tests use it.
- **Decision:** after the change, `scale-home-resume` is run 10 times on an isolated scale home,
  `.never_baselined()` (`suites.rs:1306`) is removed, and its baseline seeded. It stays opt-in.
- **Decision:** the session-start suite never runs during recovery: its launch stamps are
  unkeyed and would interleave. Its existing preconditions are checked to say so.

### 11. The concurrency default

- **Decision:** `RecoveryConfig.resume_concurrency` defaults to 6
  (`crates/keitora-tasks/src/config.rs:565`), clamped to at least 1 (`config.rs:594-595`); a
  value a person set is kept. The other places that hard-code 3:
  - `machine.rs:2001` (explicit test params) stays explicit at 3; the test at `machine.rs:2018`
    keeps asserting it;
  - `recovery_params_default_matches_documented_values` (`machine.rs:2033`) asserts 6;
  - `Sim::new` (`machine.rs:2239`) pins `resume_concurrency: 3` explicitly, so the simulator
    tests from `machine.rs:3178` on keep their numbers;
  - `config.rs:4760` asserts 6; the round-trip test at `config.rs:4794-4799`, which sets 6 to
    show a non-default value survives, sets 8.
- **Decision:** `docs/build-plan.md:189` names the real section, `[pty.herdr.recovery]`, and
  the new default.
- **Decision:** the Testing-stage run measures caps 4, 6 and 8. If 8 is clearly better with
  flat herdr calls and no worse per-lane time, the default becomes 8 and this plan says why.

## Tests (beyond rewriting what changes)

- Claim: `Launch` succeeds on a bound lane, refuses a pending one; `Resume` refuses both; the
  guard clears `pending` on early return and on panic; a launch that loses the claim leaves the
  flag and the stored conversation id untouched.
- Epoch: terminate, stop-all, release (from another thread, as the backend worker does),
  release_project, check_quit and shutdown each during a resume's launch (held at create, at
  seen, mid-watch, and just before the commit) end with no pane, the flag not live, and the
  resume `Cancelled`. Also the reverse: the actor running just after a commit closes the
  committed pane. And an actor whose write lands between a claim and the user launch's first
  write keeps `terminated`.
- Write before close: `release` and `stop_all` racing a commit never leave a bound pane with a
  flag that is not live.
- Restart abort: a user restart stopped before `close_old` closes the old pane too; one stopped
  after closes only its new pane; neither leaves a binding to a closed pane.
- Lost claim: a resume losing to a pending user launch that then fails launches the lane itself
  (not counted settled); losing to one that succeeds reports `AlreadyRunning`; a user launch
  losing to a resume gets the `RECOVERING` text.
- Drain: a death during a resume run waits for the old thread before reconcile; a user restart
  bumps the generation at `recovery_start`, so a straggler past the bound creates nothing; app
  shutdown makes stragglers abort within one step.
- Concurrency: with cap 3 and three lanes held mid-watch, all three are in flight at once
  (shared recorder shows overlap 3), and a user launch on a fourth lane completes while they
  are held.
- `UserTook`: a user launch on a queued lane removes it from the queue and the later fill
  never starts it; on a key recovery never owed it is added to `settled`; removing the last
  entry ends the run Healthy. App side: a pane launched during `Resuming` is not `Recovering`.
- `admit_session`: during `Resuming` a key not queued is admitted; a queued key is refused.
- Fallback is not load: a fallen-back resume leaves the cap where it was.
- Poller: N waiting lanes cause one `list` per tick (fake host count); a list that started
  before `create` returned never makes the new pane `Gone`; a snapshot from an older generation
  is ignored; an unreadable list keeps every watch going; the thread stops when nothing waits.
- Order: the active project's keys come first in `to_resume` and keep that order through
  `build_queue`.
- Stamps: keyed pairing, FIFO per key, `paired` false on a leftover start; early
  `Cancelled` / `AlreadyRunning` returns not stamped.
- Hooks: two Antigravity fills for different worktrees at once keep both trust entries.
- Core: `driver.rs` tests for `ResumeThreads` and the bounded drain, and the `final_cap` gauge;
  `machine.rs` tests for `UserTook`, the queued set and the stable sort.
- Probe counters: `Snapshot::gauge`, `stamp_keyed` with and without a keyed sink.

## Dependencies

- Merged `0241`: every launch binds before its watch, and its watch stays inline in the
  launch, so a launch on its own thread is self-contained.
- The isolated scale-home harness (`keitora-test-home create --world scale`) and the patched
  fork herdr, for the suite.

## Risks

- **Remaining serialisation points.** `FlagStore::update` (`sessions/flags.rs:241`) holds its
  lock across a whole-file atomic write, twice per user launch and once per resume.
  `Server::checked()` (`server/lifecycle.rs:1904`) holds the `running` lock during the ownership
  check on every call in the `Held::Job` case. Both are short; if per-lane time grows with the
  cap, they are the first suspects.
- **Shifted info metrics.** Counting `call_labeled` raises `herdr_calls` in the session-start
  suite and `counters.herdr_spawns` in the live-scale suite. Both are info metrics; their
  baselines move once, at the Testing stage.
- **Fakes with global counters.** `FakeHost`'s `calls` / `attempts` log is shared across lanes
  (`sessions/fake.rs:65-152`); concurrency tests read per-lane controls (§8) and filter the log
  by lane.
- **User launches are not memory-gated.** A burst of user launches on top of cap resumes could
  push memory, as a burst while healthy can today. Accepted; the person asked for each one.
- **No per-attempt deadline.** A truly hung herdr call would pin a resume slot. Each call has a
  deadline, so this needs a herdr bug; noted rather than fixed.
- **Pre-Resuming wait.** `user_launch_blocked_ms` still includes the server start and reconcile.
  If those alone pass 500 ms on the scale home, the target is missed for a reason outside this
  task: report it, don't widen the gate.
- **Load fallback under concurrency.** An agent that did not start still reports load (§6),
  which drops the cap to 1 while up to cap − 1 other resumes are already running. Accepted: the
  machine stops filling, the memory gate still applies, and the running ones finish their own
  watch.
- **A stagger after a real failure.** One genuinely failed resume still pauses new starts for
  `stagger_secs` (5 s, `config.rs:564`), which can miss the 8 s target on a run with a failure.
  The clean-run target stands.

## Singletonize findings

- **F1 (design flaw, fixed here).** `release` (`sessions/mod.rs:1699-1714`) and `stop_all`
  (`sessions/mod.rs:1792-1816`) close first, through the settled `map.get` / `map.all`, which
  hide a pending lane, and write the flag after. The sequence "close finds nothing (lane
  pending) → launch commits (bound, `live:true`) → actor bumps and writes `live:false`" leaves a
  committed pane running under a flag that is not live, which breaks §3's "wholly before or
  wholly after". `release_project` loops over `release`, so it inherits it. **Resolution
  (applied, the obvious minimal fix):** write (with the bump) first, then close, as `terminate`
  already does (`sessions/mod.rs:1736` then `1754`). `release` becomes `let wrote =
  write(bump, live:false); let closed = self.close(key, wt); wrote?; closed`. `stop_all` writes
  (`bump_all`, clear) then closes `map.all()`. `release_project` writes once for the project,
  then closes each settled binding of that key. Written into §3.
- **F2 (scope gap, covered).** §3's actor list missed three `release` callers:
  `set_worktrees` (backend worker, `real/surface/setup.rs:130`), agent update's `stop_session`
  (session worker, `real/surface/agent_updates.rs:85`) and `SessionPanes::kill` (transfer
  threads, `sessions/pane_io.rs:596-606`). All go through `release`, so §3 and F1 cover them;
  listed in §3 and §3.6.
- **F3 (minor, fixed here).** The holder's `attempt` could not be filled: `ResumeRunner::resume`
  takes no attempt (`driver.rs:59-67`) and nothing would read it. **Resolution:** `Holder` is
  `Launch | Resume { generation }` (§2).
- **F4 (assumption made explicit).** The generation check in `update_checked` is not atomic with
  a bump, since bumps don't take the flag lock. Safe because every bump that matters precedes
  its `map.clear`; `recovery_start` and `server_gone` are changed to bump first (§4), and `boot`
  and `release_hold` clear first but cannot overlap a resume. Written as an Assumption in §3.
- **F5 (behaviour stated).** A final flag write that fails keeps today's behaviour (pane stays
  bound, error returned, guard clears `pending`). Written into §3.
- **Corrections.** §7's hook path `hooks.rs:417-438` pointed at `fill_checked`'s file list; the
  global writers are `fill.rs:379-395` and `trust.rs:136-156` (plus `antigravity.rs:128`).
  The launch opens the task DB through `request_store_for_write` (`sessions/mod.rs:1461`), not
  `request_store_at` directly. 0241 §2 said `SessionReader::read` keeps the raw binding; the
  code uses the settled one (§3.6). `spawn_resume` starts at `driver.rs:314`; `resume_json` at
  `resume_perf.rs:194`; the check-quit list test at `sessions/tests.rs:1645-1700`; the config
  default test at `config.rs:4760`.

## Refine history

- **Round 1** (automated: code-reference check plus adversarial design review). Findings and
  decisions:
  - The first draft's claim ("no binding and not pending") refused every restart and drive
    relaunch → split into `ClaimFor::Launch` / `ClaimFor::Resume` (§2).
  - Moving resumes off the session worker let terminate, stop-all, release and shutdown be
    undone by a resume's stale flag write. Inline had been chosen to prevent exactly that
    (0177) → **Decision (person):** intent epoch plus a checked commit, field-wise flag writes,
    no dependence on the session worker (§3).
  - Resume threads from an earlier generation could make the next run skip a lane or orphan a
    pane → **Decision (person):** the driver drains them (bounded) before a start or reconcile,
    plus generation re-checks (§4).
  - The claim came after the flag read and the stored-id clear → claim first, through a guard
    (§2).
  - Global Antigravity trust/hooks files written without a lock → one lock (§7).
  - One fallback dropped the cap to 1 for the run → **Decision (person):** a fallback is not
    load (§6).
  - The probe could not measure under 500 ms → call-start timing, 50 ms polling (§10).
  - `pane list` / `process_info` are child processes the spawn counter missed, 60 to 120 a
    second at cap 6 by the round's estimate → **Decision (person):** a shared pane poller and
    counting them (§8).
  - A user launch on a queued lane left a stale "waiting" banner → `UserTook` (§5).
  - `admit_session` refused closing a user-launched pane during resume → admit keys recovery
    doesn't own (§5).
  - Shutdown and test teardown didn't wait for resume threads → bounded wait (§4).
  - Corrections: `Phase` has no `Starting` (§5 lists the real phases); transfer inject is not a
    launch; line drifts fixed; `.never_baselined()` and `resume_json` named.
  - The first draft's `unbind_if` dropped (§3).
- **Round 2** (automated: second adversarial design review, on the round 1 design):
  - The epoch in `SessionMap`, bumped before acting, left two gaps: the commit's check and
    write weren't one step, and a claim between an actor's bump and its write saw a live flag
    → the epoch moves into `FlagStore`; actors bump inside their own flag write;
    the commit is `update_checked`, which clears `pending` under the flag lock (flags → map).
    This answers round 1's open question: neither holding the map lock across the write (it
    would stall the UI's pane source) nor relying on the actor's later write (it isn't ordered)
    works (§3).
  - The shared poller could report a just-created pane `Gone` from a list that started before
    the create → ticks numbered before the list call, waiters accept only later ticks of their
    generation, no lock held during the list (§8).
  - The app blocks every non-settled pane while recovery isn't Healthy, so a pane launched
    during resume would sit behind "recovering" → `UserTook` settles any key (§5).
  - A resume losing to a pending claim was counted settled even if that launch failed → claims
    record their holder; a losing resume waits (bounded) and claims again (§2).
  - The launch's unchecked first flag write could erase `terminated` → skipped for a resume,
    checked for a user launch (§3).
  - `recovery_start` and `server_gone` didn't move the generation before a new run, so a
    straggler past the drain could create a pane on the new server → bump first (§4).
  - `release_project` missed pending lanes (`map.all()`) and already runs off the session
    worker → bump and clear every lane of the project from the flag store (§3).
  - The abort's "unbind, close the pane" could orphan an old pane on a restart → close exactly
    what the launch owns, unbind only a binding whose pane it closed (§3).
  - The hook lock missed the hook writer thread → the lock lives in keitora-core (§7).
  - `final_cap` was unreachable (production's `NoopRecorder`) → a probe gauge in the driver
    (§6).
  - Minor: shutdown bumps the generation so stragglers stop; the "shut" mark dropped; `GateView`
    gains the queued set; `UserTook` accounting and `pump` spelled out; order applied after
    dedup; `SavedLaunch` read after the claim; flaky list-count tests named; early returns not
    stamped; the lost-claim refusal keeps retryable wording; the task DB opened from several
    threads to be checked.
- **Singletonize** (automated: every reference checked against `50c48496`, the thread table
  written, the launch's shared state walked, every detail fixed to a type or a number). Findings
  F1–F5 above; F1 changed the design minimally (actors write before they close).

## Testing results

Branch rebased on `main` (`dcbc6b84`), clean. `cargo build --workspace` and
`cargo test --workspace` green; `yarn test` 121/121. The full `keitora-live` lib suite was run
repeatedly at every stage from the poller on (4 or more consecutive green runs each).

### Live: `scale-home-resume` (isolated 62-worktree scale home, fork herdr `ff4c42535533`)

The suite seeds 12 fake-agent sessions on the scale home, reboots its server, and measures their
resume plus one user launch on a spare lane. 3 runs per cap (plus a warm-up); medians:

| Metric | Before (serial, `0237` results) | Cap 4 | **Cap 6 (default)** | Cap 8 | Target |
|---|---|---|---|---|---|
| `user_launch_blocked_ms` | 32,841 | 75 | **71** | 77 | < 500 |
| `all_resumed_ms` | 30,018 | 7,585 | **5,200** | 5,033 | < 8,000 at cap 6 |
| `per_lane_ms.p50` | 2,420 | 2,470 | **2,513** | 2,547 | ≤ 3,000 |
| `per_lane_ms.p95` | 2,596 | 2,558 | **2,606** | 2,695 | ≤ 3,500 |
| `user_launch_ms` (call length) | – | 2,454 | **2,604** | 2,693 | reported |
| `user_pane_running_ms` | – | 2,613 | **2,680** | 2,987 | reported |
| `max_overlap` / `final_cap` | 1 / – | 4 / 4 | **6 / 6** | 8 / 8 | = cap |
| `herdr_spawns_per_s` | not counted | 14.8 | **17.3** | 17.4 | flat across caps ±20% |
| worker queue wait p95 | ≥ 262 ms | 32.8 ms | **32.8 ms** | 32.8 ms | reported |

- Each cap's total is whole waves of 12 lanes: 3 waves at cap 4, 2 at caps 6 and 8.
- **Decision:** the default stays 6. Cap 8 finishes only 3% sooner (within the 5.8% spread)
  and costs per-lane time and time to a running user pane.
- Spawn rate is flat from cap 6 to 8 (17.3 → 17.4/s) and 17% higher at cap 6 than at cap 4,
  inside the ±20% target: the shared poller holds.
- Every run ended "live servers, the Keitora home and herdr folders unchanged".

### Live: other scale-home suites (5 runs, gate against `main`'s baselines)

PASS: 8 gated metrics, 0 regressed, 1 improved, 7 ok. `session-start-scale-home` warm p50
298 ms against a 294 ms baseline (+1.5%). `session-start.herdr_calls.p50` reads 24 where the
baseline reads 0: CLI calls through `Server::call_labeled` are now counted (§8), so this is a
measurement change, not new work.

### Baseline

`scale-home-resume` is now baselined (10 runs at cap 6: total 5,206 ms, per-lane p50 2,538 ms, user launch blocked 75 ms) and gates `resume.all_resumed_ms` and
`resume.per_lane_ms.p50`. `resume.user_launch_blocked_ms` is too noisy at tens of milliseconds
for a relative gate (58% spread), so it is a hard check: at most 500 ms. The suite stays
opt-in.

### Pre-existing flakes (not this branch)

Filed as task #276: two `keitora-app` `focus::tests::a_stream_ending_*` tests (fail in 2 of 3
full runs on `main` itself), the `keitora-core` deps service-host status race, and two rare
turn-engine timing tests in `keitora-live`.

### Not run

- An interactive smoke of the app on a Test home. The live suites drive the real backend and a
  real fork server through boot, resume and a user launch, but no person clicked through the
  app. Owed.

## Loss check

Compared the proposal (`ed66b35f`), both refine rounds (`8ebb0e46`, `50c48496`) and the
singletonized document (`ad72a5c0`): 38 items preserved, 18 modified with a recorded reason, 3
dropped with a recorded reason. Restored: the load-fallback-under-concurrency risk (dropped in
round 1 without a note), the reason `all_resumed_ms` targets 8 s rather than 30 s ÷ cap, and the
reason `max_overlap` is reported rather than checked.

## Decisions made during refine

Who: **person** = the person driving the work; **R1** / **R2** = automated review rounds;
**S** = Singletonize, as the obvious reading of a decision already made.

- Claim split into `ClaimFor::Launch` / `ClaimFor::Resume` (R1).
- Claim taken first, through a guard; every read after it (R1).
- Intent epoch, checked commit, field-wise flag writes, no dependence on the session worker
  (person).
- Drain of old resume threads plus generation re-checks (person).
- A fallback is not load (person).
- Shared pane poller and counting herdr CLI calls (person).
- One lock for the global Antigravity files (R1), placed in keitora-core (R2).
- Call-start timing and 50 ms probe polling (R1).
- `UserTook` (R1), settling any key in any phase (R2).
- `admit_session` admits keys recovery doesn't own (R1), through a queued set in `GateView` (R2).
- Bounded shutdown wait for resume threads (R1).
- `unbind_if` dropped (R1).
- Epoch moved into `FlagStore`, bumped inside the actor's write; commit through
  `update_checked`, lock order flags → map (R2).
- Poller ticks numbered before the list, generation-stamped, no lock during the list (R2).
- Claims record a holder; a losing resume waits, bounded, and claims again (R2).
- First flag write skipped for a resume, checked for a launch (R2).
- Generation bumped at `recovery_start` and before `server_gone`'s clear (R2).
- `release_project` bumps and clears from the flag store (R2).
- Abort closes exactly what the launch owns (R2).
- `final_cap` as a probe gauge (R2).
- Actors write before they close: `release`, `release_project`, `stop_all` (S, F1).
- `Holder` without `attempt` (S, F3).
- Concrete types and signatures for the claim, `LaneHold`, `FlagStore`, `PanePoller`,
  `ResumeThreads`, `UserTook`, `GateView::queued`, keyed stamps, `with_shared_recorder` and the
  `final_cap` gauge (S).
- Refusal texts and the lost-claim wait (100 ms poll, 21 s bound) (S).
- Step-boundary check points, and "lock-free epoch read" defined as one atomic load (S).
- Herdr `process-info` batching out of scope; per pane stays (S).
- `Sim::new` pins cap 3; default tests assert 6; the round-trip test uses 8 (S).
- The probe reads the user pane's status through `AppDriver::attached`, as info (S).

## Open questions

None.
