# 0177 / 04 — GPUI recovery on the session server

Source: `proposal.md` revision 5, section 6 (threads, `Executor`, runner contract, generation, inputs,
gate, `AlreadyRunning`, boot, injection point) and the `recovery_resume_now` / `recovery_focus` /
`recovery_start_fresh` implementations of sections 3 and 9.
Paths are repo-relative. `be/` means `gpui/backend-real/src/`.

## Goal

Run the shared `RecoveryMachine` (through the shared driver) over the real backend's session server:
when the server dies, restart it (memory gate, backoff, crash-loop limit), relaunch the sessions that
were live (each resuming), and report every phase through `daemon_recovery()` and
`Event::DaemonRecovery`. Boot resume goes through the same machine and is reported the same way.
`recovery_resume_now`, `recovery_focus` and `recovery_start_fresh` act on the machine. A gate keeps
user actions from racing recovery.

## Context it depends on

- `01-shared-extractions.md`: `keitora_core::recovery::driver::{Driver, Executor, ResumeRunner,
  ResumeReport, ResumeDispatch, GateView, Recorder}`, and (Finding 1 of that doc) the handle
  (`RecoveryHandle`, `Parked`, `controller`, `TransferGuard`, `PayloadReader`) moved to core as well. This doc
  assumes they are in `keitora_core::recovery::driver`.
- `02-backend-surface-and-contract.md`: the contract cases 4 to 8 and the `Subject` capabilities this
  doc must satisfy; the Backend method signatures.
- `03-gpui-resume.md`: `launch_target(.., restart, fresh)`, the resume store, `check_quit`, `Seen::Gone`,
  the early-exit fallback. The runner here calls the same launch path.
- `06-live-and-managed.md`: `live_agents` filters which keys `reconcile` returns on the live home.
- Verified machine facts (`crates/keitora-core/src/recovery/machine.rs`):
  - `Event::UserRestart` is accepted only in `Healthy | Down | AwaitHeadroom | Paused` (`:647-654`), so during
    `Restarting`, `Reconciling` and `Resuming` it is ignored.
  - `Event::BootRecovery` is accepted only in `Healthy` (`:655-662`); `ExplicitStop` at `:663`
    (`explicit_stop` `:1535-1547`); `UserFocus` / `UserStartFresh` call `promote` (`:665-666`, `:1264-1298`),
    which acts only when the server is up and the phase is `Healthy | AwaitHeadroom | Resuming` (or `Paused` for a
    headroom-cap pause); `Cancel` `:667`; `CancelProject` `:668`.
  - `process_death` drops a death whose `instance` equals `last_dead` (`:764-767`); the generation of a
    death, of a user restart and of the queue come from the event (`:769`, `:972`, `:1462`); `ServerStarted`
    carries none.
  - `StartServer { stop_first, how }` (`:246-250`); `stop_first` is `was_up` for a user restart (`:1483-1486`).
  - `ResumeOutcomeKind` (`:133-146`): `Resumed`, `Continued`, `StartedFresh`, `Failed(String)`, `AlreadyRunning`,
    `Cancelled`.
- Tauri's runner contract is `tauri/mod.rs:1670-1745` (`BackendResumeRunner`); its gate rules are
  `tauri/recovery/mod.rs:84-116` and `tauri/gate.rs:24-46`; its entry-point use of the gate is `tauri/mod.rs:1378`
  (driver resume: `admit(Some(key))`), `:2572`, `:2639`, `:3019`, `:3039` (user spawn and similar: `admit(None)`) and
  `:2689`, `:2793-2967`, `:2983`, `:3000` (acting on a live session: `admit_session`).
- Current GPUI code this replaces: `daemon_recovery` always healthy (`be/real.rs:1545-1548`),
  `recovery_resume_now` a no-op (`:1822-1824`), `daemon_restart` is `session_job(|se, s| se.restart_daemon(s))`
  (`:1619-1621`), `Sessions::boot` calls `self.resume(s)` on the sandbox only (`be/sessions/mod.rs:243-270`),
  `Sessions::resume` (`:322-336`), `server_gone` (`:295-310`), `shutdown` (`:811-822`), `restart_daemon`
  (`:824-835`), `terminate` (`:749-775`), `stop_all` (`:777-798`).

## Files

Create:
- `be/sessions/recovery.rs` (new): the executor, the runner, the gate, the payload mapping, the handle wiring.

Edit:
- `be/sessions/mod.rs`: `Sessions` fields (`generation`, `starts` counter, recovery link, snapshot), `Server`
  (`:116-124`, add `instance`), `boot` (`:243-270`), `server_gone` (`:295-310`), `shutdown`, `restart_daemon` (replaced by
  `user_restart`), `terminate`, the module doc (`:1-47`).
- `be/real.rs`: `with_parts` / `with_flow_parts` (`:1091-1170`), `wait_for_sessions` (`:1178-1184`), `daemon_recovery`
  (`:1545-1548`), `daemon_restart` (`:1619-1621`), `daemon_shutdown` (`:1630-1631`), `recovery_resume_now`
  (`:1822-1824`), new `recovery_focus` / `recovery_start_fresh`, the gate checks in `session_launch`,
  `session_restart`, `session_terminate` (`:1585-1601`), `remove_project` (`:1459-1474`).
- `be/flows/mod.rs`: `Holds`, `HoldGuard` (`:90-117`).
- `be/real_tests.rs`, `be/sessions/tests.rs`, `be/flows/tests.rs` (`boot_resume_skips_a_held_key` `:1536`).
- `crates/keitora-core/src/recovery/driver.rs` (the controller signature, see Findings, item 2).

## Design

### 1. Wiring

`RealBackend::with_flow_parts` (`be/real.rs:1101-1170`) builds, when it has sessions, after both the `Sessions` and
the session `Worker` exist (`:1127-1136`):

```rust
let (handle, view, parked) = keitora_core::recovery::driver::controller(params);
se.attach_recovery(handle, view);                 // Sessions: OnceLock<Recovery { handle, view }>
parked.spawn(Box::new(GpuiExecutor { .. }))?;     // the thread "keitora-real-recovery"
```

`params` is `SessionTuning.recovery` or, by default, `RecoveryParams::from_config(&user.pty.herdr.recovery)` where
`user` is `state.load()` (the Home's registry, `UserConfig.pty.herdr.recovery`, the same setting Tauri reads,
`tauri/mod.rs:1990`); a failed load uses `RecoveryParams::default()`. It is read once, at construction.

**Injection point (new), gated for tests.** `SessionTuning`, `with_parts` and `with_flow_parts` are `#[cfg(any(test, feature = "test-support"))]`-gated and re-exported with `sessions::fake` (03, Design 8) so the app's banner test can use them.

**Injection point (new).** `with_parts` and `with_flow_parts` (`be/real.rs:1091`, `:1101`) gain a last parameter
`tuning: SessionTuning`:

```rust
#[derive(Default)]
pub(crate) struct SessionTuning {
    pub recovery: Option<RecoveryParams>,                  // None: from the registry
    pub headroom: Option<Arc<dyn keitora_core::headroom::Headroom>>,   // None: SystemHeadroom
    pub live_launcher: Option<Arc<dyn LiveAgentLauncher>>,             // None: the production one (06)
}
```

Callers to update: `real.rs:1079` and `:1088` (`SessionTuning::default()`), `real_tests.rs:180` (`quiet_sessions`, a
`SessionTuning` parameter with a default), `be/flows/tests.rs:298`, `:578`, `:1154`, `:1867` and
`be/real_tests.rs:1802`, `:1826` (`with_flow_parts`). Tests (and the contract subject, `02`) pass zero backoff and a
fixed or switchable headroom.

`Dispatch`: the driver runs with `ResumeDispatch::Inline` (each resume runs on the driver thread, which submits a
worker job and waits). Concurrency is therefore 1 in practice, whatever `resume_concurrency` says.

### 2. Threads and deadlock rules

Host calls that recovery makes run as jobs on the session worker (`be/real.rs:835-873` `Worker`, a single FIFO
thread), so they are serialized with the user's session actions. Each `Executor` / `ResumeRunner` call that touches
the host submits a worker job and waits for its answer:

```rust
fn on_worker<T: Send + 'static>(&self, f: impl FnOnce(&Arc<Sessions>, &Arc<State>) -> T + Send + 'static) -> Option<T>
// queues a Job (Worker::queue, `be/real.rs:855`) that sends f's result on a sync_channel(1); recv()s it.
// None when the worker has stopped (the backend is being dropped): the executor answers Err("the backend has stopped").
```

Rules that keep this deadlock-free:
1. **No worker job ever waits on the driver.** Worker jobs only *send* events to it (`RecoveryHandle` methods are
   non-blocking). `on_worker` must never be called from the session worker thread (debug-assert it by thread name).
2. `daemon_restart` is **not** a worker job: it is no longer `session_job`. Called from its caller's thread
   (`be/real.rs:1619`): without sessions it returns `no_private_server()`; otherwise it reads the published
   `GateView`; if the phase is `Restarting`, `Reconciling` or `Resuming` it returns
   `BackendError::Unavailable("the session server is recovering")` (the machine would ignore the event anyway); else
   it calls `Sessions::user_restart` (below), which bumps the generation and sends `UserRestart`, then waits (bounded,
   2 s, polling every 2 ms) until the gate's phase has left `Healthy`, as Tauri's `wait_left_healthy` does
   (`tauri/mod.rs:1305`, `:1399-1406`), so the caller never reads a stale `Healthy` afterwards. In `Down`,
   `AwaitHeadroom` or `Paused` the phase is already not `Healthy`, so it returns at once.
3. **Exceptions, called out.** Transfer threads close panes through `PaneControl::kill` -> `Sessions::release`
   (`be/sessions/pane_io.rs:252-263`, `be/flows/transfer.rs:84-103`) and write the store through `set_resume_record`
   (`crates/keitora-core/src/transfer/flow.rs:94-100`). They run on their own threads, not the worker. The resume store
   sits behind a `Mutex` (03); the transfer's pane close stays as it is today, under the transfer hold that recovery
   respects (`TransferLock`, section 6).

### 3. The `Executor`

`be/sessions/recovery.rs` implements `Executor` (`sample_headroom`, `start_server`, `reconcile`, `resume_runner`,
`notify`, `emit`):

| Method | Implementation |
|---|---|
| `sample_headroom` | `tuning.headroom` or `SystemHeadroom`, called on the driver thread (no host call) |
| `start_server(stop_first, how)` | worker job. With `stop_first` (a `UserRestart`, `machine.rs:1483-1486`): if `connected()`, `host.stop()?` and `stopped("restarting")`, then `map.clear()`. Then the shared start step of `boot` (below): `host.start()`, bump `Server.epoch`, record status, send `DaemonStatus`, `watch_exit(epoch)`, send `SessionsChanged`. Returns `ServerInstance { pid: status.pid.unwrap_or(0), start_time: <start counter> }` or `Err(text)` |
| `reconcile(generation, observed)` | worker job: always `ReconcileOutcome::NewGeneration { to_resume }` (a restarted server keeps no panes, so `Adopted` never occurs). `to_resume` is every flag in `FlagStore::flags().to_resume()` (live and not terminated; a quit agent has `live = false`, 03) whose registry key and worktree still resolve (`Sessions::target_key`, as `Sessions::resume` does, `be/sessions/mod.rs:322-336`), mapped to `SessionKey { project: resolved, worktree }`, **sorted** by `(project, worktree)` (`crates/keitora-core/src/server.rs:104-111`), **and** on the sandbox home, or on the live home only with `live_agents` on **and** `LiveAgentLauncher::can_launch()` true (06; production cannot launch until #184, so live lanes are never queued until then). This one filter serves boot and every death |
| `resume_runner` | an `Arc<GpuiRunner>` (section 4) |
| `emit(payload)` | maps the payload (below), stores it as the snapshot `daemon_recovery()` returns, and sends `Event::DaemonRecovery(snapshot)` |
| `notify` | a no-op: backend-real has no notification path and the banner carries it. Named as a follow-up |

`ServerInstance.start_time` is a per-`Sessions` start counter that starts at 1 and never repeats (never 0, which
`same_process` reads as "unknown", `crates/keitora-core/src/server.rs:25-33`), so two starts never compare equal even
when a fake host reuses a pid (`machine.rs:764-767` drops a death equal to `last_dead`).

**Payload mapping (new).** `keitora_core::recovery::payload::RecoveryPayload` -> `keitora_ui_model::DaemonRecovery`
(`gpui/model/src/types.rs:492-515`): `phase` by variant name (`Phase` and `RecoveryPhase` both have `Healthy, Down,
AwaitHeadroom, Restarting, Reconciling, Resuming, Paused`), `reason`, `reason_code` (`Option<&'static str>` to
`Option<String>`), `queue` (`QueueItem.state` `"queued" | "resuming" | "suspended"` to `RecoveryItemState`),
`settled`, `resumed`, `failed`, `total`, `generation`, `can_resume_now`, `seq`.

### 4. The runner (port of Tauri's contract, `tauri/mod.rs:1679-1745`)

`GpuiRunner::resume(key: &SessionKey, generation, mode) -> Option<ResumeReport>`, one worker job per call, in this
order:

1. Skip (`None`) when `generation != Sessions::generation()`: a death or restart superseded it; touch nothing.
2. Resolve the registry key from `key.project` (`crate::real::resolve_unique`, as `Sessions::target` does,
   `be/sessions/mod.rs:402-411`) and the target (`target_in`); on error `Failed("worktree no longer exists")`.
3. `Cancelled` when the key's flag is terminated **or** not live (terminated, or the agent quit, 03; `stop_all`
   also clears `live`).
4. `AlreadyRunning` when `map.get(&t.key, wt).is_some() || map.pending(&t.key, wt)` (the map is keyed by registry
   key). Checked after the generation skip. `Binding.gen` counts one key's launches, not server generations
   (`be/sessions/map.rs:18-19`), but every path that bumps the server generation clears the map first (below), so no
   new field is needed. A user launch that ran first is therefore never closed and replaced.
5. `ResumeMode::Fresh`: `launch_target(.., restart = false, fresh = true)`. (The `agent_for` of 03 observes, then
   clears the row; Tauri clears before launching, `tauri/mod.rs:1696-1700`; the result is the same row state.)
   `ResumeMode::Stored`: `fresh = false`.
6. Map the launch result (`launch_target` returns `LaunchResult { gen, outcome: ResumeOutcome, fell_back: bool }`,
   see 03) to `ResumeOutcomeKind::{Resumed, Continued, StartedFresh}`; an error to `Failed(e.message())`.
7. `load_related = fell_back || timed_out`, where `timed_out` is a launch that failed with the "the pane never ran
   ..." error (a pane that never showed its agent within `SEEN_CAP`, the nearest thing to Tauri's timeout; decided).
8. A launch that errors after the transfer hold (`s.holds.held`) says `Failed("a transfer is running for @wt")`
   exactly as `Sessions::resume` does today (`be/sessions/mod.rs:326-330`).

Serial resumes cost up to `SEEN_CAP` (5 s) each, plus `EARLY_EXIT_WINDOW` (2 s) only after a Resume or Continue.
That is acceptable for a handful of lanes and is reported in the final report.

### 5. Generation

The machine copies the generation from the death or user-restart event and stamps the queue with it
(`machine.rs:769`, `:972`, `:1462`); `ServerStarted` carries none. So, as in Tauri (`tauri/mod.rs:391`,
`:3226-3232`), `Sessions` keeps a monotonic server generation (`AtomicU64`, new; `bump_generation() ->
Generation`, `generation() -> Generation`) and bumps it **when the server goes**, before sending the event:
- in `server_gone` (`be/sessions/mod.rs:295-310`);
- in `user_restart` (new, replaces `restart_daemon` `:824-835`), before `UserRestart`;
- at boot, before `BootRecovery`;
- in `shutdown` (`:811-822`), before `ExplicitStop` (so a resume still in flight on the worker is skipped).

Every one of these paths clears the map first (`server_gone` `:306`, `shutdown` `:804`, the old `restart_daemon`
`:829` now the `stop_first` start of section 3), which is what makes `AlreadyRunning` correct. `Server.epoch` also
bumps on every start, stop and exit and is not reused; it is a separate counter (stale-exit filter).

`Server` (`be/sessions/mod.rs:116-124`) gains `instance: Option<ServerInstance>` recorded at each start, so a death
event names the process that died.

### 6. The machine's inputs

| Input | GPUI source |
|---|---|
| boot | `host.start()` stays the worker's first job (`be/real.rs:1127-1136`). Then, in `Sessions::boot`, after recording the status and `watch_exit`: `handle.boot_recovery(<bumped generation>, Some(instance), true, 0)` (`BootRecovery { generation, live: Some(instance), bypass_gate: true, owed: 0 }`), which goes straight to reconcile (`machine.rs:1508-1528`); the owed keys come from `reconcile`. `boot()` no longer calls `self.resume(s)` (`be/sessions/mod.rs:265-268`), or boot would resume twice (`Sessions::resume` is deleted; its body is the runner). If `host.start()` fails: `handle.boot_recovery(<bumped>, None, true, 0)` hands the retries to the machine (it goes `Down` then `AwaitHeadroom` then `Restarting`) and `boot` still returns the error |
| server death | `watch_exit` -> `server_gone(epoch, why)`: existing bookkeeping (epoch bump, status `None`, `map.clear()`, `DaemonStatus`, `SessionsChanged`), then bump the generation, then `handle.death(DeathEvent { exit_code: None, signal: None, source: DeathSource::Child, uptime: now - started_at, headroom_at_death: None, instance: <Server.instance>, detected_at: SystemTime::now() }, generation)`. A stale exit (epoch mismatch) sends nothing |
| Settings -> Restart | `UserRestart` (section 2, rule 2) |
| `daemon_shutdown` | `ExplicitStop` (`machine.rs:663`, `:1535-1547`), sent from `Sessions::shutdown` before it stops the server |
| `stop_all_sessions` | **no machine event** (decided: `ExplicitStop` goes on `daemon_shutdown` only): it clears every `live` flag, so the runner answers `Cancelled` for queued keys |
| `recovery_resume_now` | `handle.resume_now()` (`UserResumeNow`), returns `Ok(())` |
| `recovery_focus(p, w)` | `handle.focus(&SessionKey { p, w })` (`UserFocus`), `Ok(())` |
| `recovery_start_fresh(p, w)` | `handle.start_fresh(&key)` (`UserStartFresh`); the handle returns `false` when the cache has no entry for the key that is not already `resuming` (the caller then restarts it fresh the ordinary way) |
| `session_terminate` | `Cancel(key)` first, see the gate |
| a project's removal | `CancelProject(<resolved name>)`: `RealBackend::remove_project` (`be/real.rs:1459-1474`) reads the resolved name from the registry entry before removing it and calls `handle.cancel_project(&resolved)`; the closure gets an `Arc<Sessions>` clone |
| a transfer hold | `TransferLock(key, true)` from `Holds::hold` (`be/flows/mod.rs:97-104`) and `false` from `HoldGuard::drop` (`:113-117`): `Holds` gets an optional hook set by `Sessions::attach_recovery`, and `HoldGuard` keeps the `TransferGuard` that `handle.transfer_lock(&key)` returns |

The machine's `Observed` input is **not fed** (decided): no Backend call matches, so there is no `Observed` input in GPUI.

### 7. The gate

The gate follows Tauri's admit rules (`tauri/recovery/mod.rs:84-116`), over the `GateView` the driver publishes
(`phase`, `inflight`, `settled`, `driver.rs:176-179` publishes it before any command of a step runs). `GateRefusal`
and `ServerGate` live in the Tauri app (`tauri/gate.rs:24-46`), so GPUI has its own small function in
`be/sessions/recovery.rs`:

```rust
fn admit_user(view: &GateView) -> Result<(), BackendError>          // launch and restart (Tauri `admit(None)`)
fn admit_session(view: &GateView, key: &SessionKey) -> Result<(), BackendError>   // closing a pane (Tauri `admit_session`)
```

- **Decided (Tauri's rule):** a user launch or restart is refused outside `Healthy`, with **no** settled-key exception and no
  in-flight exception; the settled-key exception applies only to actions on a live session (`admit_session`, closing a pane).
- `admit_user`: `Healthy` admits; `Paused` is refused with the Paused text; every other phase with
  `BackendError::Unavailable("the session server is recovering")`. (Tauri admits an in-flight key for the driver's
  own resume only; the runner's launches here do not pass through the gate at all, see below.)
- `admit_session`: `Healthy` admits; `Paused` refused; a key in `settled` is admitted in every other phase; in
  `Resuming` a key in `inflight` is admitted; otherwise "recovering".
- **Terminate always persists the terminated flag and sends `Cancel(key)` first** (as Tauri, `tauri/mod.rs:2983-3007`);
  only closing a pane is gated by `admit_session`. `Sessions::terminate` (`be/sessions/mod.rs:760-786`) therefore: finds
  the target, refuses a held transfer, writes the flag, sends `Cancel`, and **drops its `require_up()`** (a terminate
  while the server is down persists the flag and cancels, then returns `Ok`); then, if connected, it closes the pane
  under `admit_session`, and returns the gate's refusal after the flag is persisted when refused (Tauri's `admitted?`
  ordering).
- The checks sit at the `Backend` entry points in `be/real.rs`: `session_launch`, `session_restart` (`admit_user`)
  and `session_terminate` (`admit_session` for the close). The runner's own launches are worker jobs that do not pass
  through them.

### 8. Boot and `wait_for_sessions`

`wait_for_sessions()` (`be/real.rs:1178-1184`, used by `be/real_tests.rs:32-33` and `be/sessions/tests.rs:56`) now
resolves once the worker has run its queue **and** the boot episode has settled: the snapshot `seq >= 1` (the driver
has published at least once) **and** the published `GateView.phase` is `Healthy`, `AwaitHeadroom` or `Paused`. It
polls every 5 ms and gives up (resolves `Ok`) after 30 s. This is what makes a launch right after it admitted
(contract case 6 in 02). With no host it still resolves at once.

### 9. `AlreadyRunning`, again, and the `daemon_*` reads

`daemon_status` / `daemon_stats` are unchanged (read directly, `be/real.rs:1521-1539`). `daemon_recovery()` returns the
stored snapshot (healthy before the first one; healthy without a host).

## Tests

All on the sandbox, with `FakeHost` (03), zero-backoff `RecoveryParams` and an injected headroom.
- Runner contract (`be/sessions/tests.rs`, Windows-gated like the launch tests): a stale generation is skipped
  (`None`) and touches nothing; a terminated key and a quit key give `Cancelled`; a key already bound or pending gives
  `AlreadyRunning` and its pane is not closed; `Mode::Fresh` clears the row first and the outcome is `StartedFresh`;
  `fell_back` makes `load_related` true.
- Boot: the server's start is followed by `BootRecovery` (a recorded handle shows the event and the bumped generation);
  `boot()` resumes nothing by itself; a failed `host.start()` sends `BootRecovery { live: None }`; a live flag is resumed
  once (not twice); a live lane (`SessionMode::LiveShell`) is not resumed without `live_agents` (06).
- Death: `FakeHost::crash` -> `Down` -> ... -> `Healthy`, sessions resumed with `ResumeNotice`s, counted in `resumed`; a
  terminated session and a quit session are not resumed; the same fake pid after a crash does not hide the second death
  (distinct `start_time`); `daemon_recovery()` equals the last `Event::DaemonRecovery`.
- User restart: `daemon_restart` in `Healthy` goes `Restarting` ... `Healthy` and clears the map first (`stop_first`);
  during `Resuming` it returns the "recovering" refusal without waiting; `daemon_shutdown` sends `ExplicitStop` and no
  resume follows.
- Terminate while the server is down (updated tests): `be/sessions/tests.rs` helper `every_action` (`:63-81`) lists `terminate` as
  `Unavailable` for the no-host, occupied and not-ours cases. Terminate now drops `require_up`, so with a host whose server is down
  (occupied, never started) it persists the flag, sends `Cancel` and returns `Ok`; keep it `Unavailable` only with **no host**
  (`session_job` refuses first) and, with a running server, when the close is refused after the flag is down
  (`terminate_persists_the_flag_before_closing_the_pane`, `be/sessions/tests.rs:263-285`, unchanged). Add
  `terminate_while_the_server_is_down_persists_the_flag_and_cancels`.
- Gate: in each non-`Healthy` phase `session_launch` / `session_restart` are refused with the right text (`Paused`
  distinct); terminate persists the flag and `Cancel`s while refused-closing; a settled key may be closed.
- `recovery_resume_now` ends an `AwaitHeadroom` wait (starved headroom); `recovery_focus` resumes a queued key first;
  `recovery_start_fresh` returns `true` then `false`, and the row is cleared and the notice reads as per 02.
- Transfer hold: `Holds::hold` sends `TransferLock(.., true)`, its drop `false`; a held key is not resumed
  (`be/flows/tests.rs:1536` `boot_resume_skips_a_held_key`, updated to the new boot).
- `remove_project` sends `CancelProject` with the resolved name.
- Mapping: a table test `RecoveryPayload` -> `DaemonRecovery` over every phase and item state.
- The eight contract cases of 02 on the real backend (`launches: #[cfg(windows)]`) and `wait_for_sessions` gating
  case 6.
- Existing tests updated: `be/sessions/tests.rs:341` (daemon shutdown), `:435`, `:457`, `:469`, `:683`, `be/real_tests.rs:642`
  (`recovery_is_healthy_and_resuming_is_a_no_op_without_a_server`, unchanged expectations without a server).

## Out of scope

- Notifications (`notify` is a no-op; the banner carries it; named as a follow-up in the report).
- Tauri's keymap, reconcile and watchdog; GPUI keeps its flags, exit watch and `host.list()`.
- `Observed` busy lists (no Backend call feeds them).
- The per-pane recovery UI (05) and the managed server's own recovery (06).

## Open items

None. Decided as chosen in the first draft: the Paused refusal text is `"the session server's recovery is paused"`; the
machine has no `Observed` input in GPUI; `timed_out` is the "pane never ran" launch error; `wait_for_sessions` waits for
the boot episode with a 5 ms poll and a 30 s limit; `daemon_restart` waits up to 2 s for the gate to leave `Healthy`; the
runner is serial (`ResumeDispatch::Inline`) whatever `resume_concurrency` says.

## Findings for the planner

All resolved.

1. Resolved (follow Tauri): a user launch or restart is refused outside `Healthy` (`admit(None)`: `tauri/mod.rs:2572`, `:2639`);
   the settled-key exception exists only for live-session actions (`admit_session`: `:2689`, `:2793`-`:3000`); the in-flight
   exception is the driver's own `admit(Some(key))` (`:1378`), which in GPUI does not pass the gate. The proposal's section 6
   is corrected.
2. Resolved: `controller()` in core returns `Arc<RwLock<GateView>>`; Tauri wraps it in `RecoveryGate::from_view` (01).
3. Resolved: `ExplicitStop` goes on `daemon_shutdown` only (Tauri sends it only from `shutdown`, `tauri/mod.rs:3158-3164`);
   `stop_all_sessions` sends no machine event. The proposal's section 6 table is corrected.
4. Resolved: `terminate` drops `require_up` and always persists the flag and sends `Cancel`; the pinned test helper
   `every_action` (`be/sessions/tests.rs:63-81`) and its callers are updated (Tests).
5. Resolved: `UserRestart` is ignored in `Restarting`, `Reconciling`, `Resuming` (`machine.rs:647-654`), so `daemon_restart`
   refuses there; `BootRecovery` is sent once from `Healthy`.
6. Citation drift corrected against the rebased tree (`a964a585`): `be/real.rs` has moved by about 90 lines (`session_launch`
   `:1592`, `session_restart` `:1598`, `session_terminate` `:1586`, `daemon_restart` `:1619`, `daemon_shutdown` `:1630`,
   `recovery_resume_now` `:1822`, `daemon_recovery` `:1545`, `remove_project` `:1459`, `with_parts` `:1091`,
   `with_flow_parts` `:1101`, `wait_for_sessions` `:1179`, `session_job` `:1187`, the general `job` `:1303`, `Worker` `:835`);
   `be/sessions/mod.rs`: `boot` `:243`, `server_gone` `:295`, `resume` `:322`, `terminate` `:760`, `stop_all` `:788`,
   `shutdown` `:811`, `restart_daemon` `:824`. The machine and Tauri citations are unchanged: `tauri/recovery/mod.rs:83-118` is
   `:84-116`; `tauri/mod.rs:1679-1730` is `:1670-1745`; `machine.rs:1508-1528` is the body of `process_boot`.
