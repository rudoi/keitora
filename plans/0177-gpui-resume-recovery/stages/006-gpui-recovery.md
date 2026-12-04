# 006 - GPUI recovery on the session server

## Goal

Run the shared `RecoveryMachine` through the shared driver over the real backend's session server: when the server dies, restart it (memory gate, backoff, crash-loop limit), relaunch the sessions that were
live (each resuming), and report every phase through `daemon_recovery()` and `Event::DaemonRecovery`. Boot resume goes through the same machine. A gate keeps user actions from racing recovery. `recovery_resume_now`,
`recovery_focus` and `recovery_start_fresh` act on the machine. Contract cases 3, 4, 5, 7 and 8 run on the real backend; case 6 is a real-backend test.

## Design docs

`04-gpui-recovery.md` (all); `02` cases 3 to 8 and the `Subject` crash capability; `proposal.md` section 6.

## Prerequisites

Stages 2 (driver, handle), 3 (Backend calls, contract functions), 4 (launch path, store, `FakeHost` gating), 5 (`check_quit`, `Seen::Gone`, `LaunchResult.fell_back`).

## Implementation

Paths: `be/` = `gpui/backend-real/src/`. Tests are on the sandbox with `FakeHost`, zero-backoff `RecoveryParams` and an injected headroom. Work in this order, failing test first at each step.

1. **`SessionTuning` and wiring.** `#[derive(Default)] pub(crate) struct SessionTuning { recovery: Option<RecoveryParams>, headroom: Option<Arc<dyn Headroom>> }` (gated under `any(test, feature = "test-support")` with `with_parts`/`with_flow_parts`, re-exported from `be/lib.rs`).
   `with_parts` and `with_flow_parts` gain a last `tuning` parameter; update callers (`real.rs:1079`, `:1088`, `real_tests.rs:180` `quiet_sessions`, `be/flows/tests.rs:298, :578, :1154, :1867`, `be/real_tests.rs:1802, :1826`). With sessions and the session worker built, call
   `keitora_core::recovery::driver::controller(params)`, `se.attach_recovery(handle, view)` (`OnceLock<Recovery>`), and `parked.spawn(Box::new(GpuiExecutor { .. }))` on a thread named `keitora-real-recovery`. `params` is `tuning.recovery` or `RecoveryParams::from_config(&user.pty.herdr.recovery)` (default on a failed load), read once.
2. **Payload mapping** (`be/sessions/recovery.rs`, new). Failing table test: `RecoveryPayload` -> `DaemonRecovery` over every phase and item state (`phase` by variant name, `reason`, `reason_code`, `queue` states, `settled`, `resumed`, `failed`, `total`, `generation`, `can_resume_now`, `seq`).
3. **Generation and server identity** (`be/sessions/mod.rs`). Tests: `bump_generation()` is monotonic; two starts of a fake host that reuses a pid give distinct `ServerInstance.start_time` (a counter from 1, never 0); a stale exit (epoch mismatch) sends nothing. Add `generation: AtomicU64`, `starts` counter, `Server.instance`, and bump the generation
   in `server_gone`, `user_restart`, boot and `shutdown`, always before sending the event; every such path clears the map first.
4. **Executor** (`GpuiExecutor`): `on_worker` helper (queues a worker `Job`, waits on a `sync_channel(1)`; `None` when the worker stopped; debug-assert never called from the session worker thread). `sample_headroom` (tuning or `SystemHeadroom`); `start_server(stop_first, how)` as a worker job (`stop_first`: `host.stop()` and `stopped("restarting")` then `map.clear()`; then the shared start step of boot: `host.start()`,
   epoch bump, status, `DaemonStatus`, `watch_exit`, `SessionsChanged`), returning `ServerInstance`; `reconcile` -> always `NewGeneration { to_resume }`: flags that are live, not terminated and not quit, resolvable, mapped to `SessionKey { resolved, worktree }`, **sorted**, **sandbox home only** (the live-lane condition is added in stage 9; until then live lanes are never queued);
   `emit` stores the snapshot `daemon_recovery()` returns and sends `Event::DaemonRecovery`; `notify` is a no-op (named as a follow-up in the report). Dispatch is `ResumeDispatch::Inline` (serial).
5. **Runner** (`GpuiRunner`), failing tests first (`be/sessions/tests.rs`, Windows-gated): a stale generation is skipped (`None`) and touches nothing; a terminated key and a quit key give `Cancelled`; a bound or pending key gives `AlreadyRunning` and its pane is not closed; `ResumeMode::Fresh` clears the row and the outcome is `StartedFresh`; `fell_back` makes
   `load_related` true; a held transfer gives `Failed("a transfer is running for @wt")`. Order of checks as `04` section 4 (generation skip, resolve target or `Failed("worktree no longer exists")`, `Cancelled`, `AlreadyRunning`, launch with `fresh` per mode, map the `LaunchResult`, `load_related = fell_back || timed_out` where `timed_out` is the "the pane never ran" error).
6. **Machine inputs** (`be/sessions/mod.rs`, `be/real.rs`, `be/flows/mod.rs`). Tests per `04` section 6: boot sends `BootRecovery { generation: bumped, live: Some(instance), bypass_gate: true, owed: 0 }` after the status record and `watch_exit` (use a recording handle) and `boot()` resumes nothing itself (delete `Sessions::resume`; its body is the runner), a failed
   `host.start()` sends `BootRecovery { live: None }` and `boot` still returns the error, a live flag is resumed once not twice; death: `server_gone` bumps then sends `DeathEvent { source: Child, instance, .. }`; `daemon_restart` is **not** a worker job (reads the `GateView`; in `Restarting | Reconciling | Resuming` returns
   `Unavailable("the session server is recovering")`; else `Sessions::user_restart` bumps, sends `UserRestart`, waits up to 2 s polling every 2 ms for the phase to leave `Healthy`), clears the map first (`stop_first`); `daemon_shutdown` sends `ExplicitStop` before stopping; `stop_all_sessions` sends no event; `recovery_resume_now` -> `resume_now`, `recovery_focus` -> `focus`,
   `recovery_start_fresh` -> `start_fresh` (replace the stage 3 placeholders); `session_terminate` sends `Cancel(key)`; `remove_project` reads the resolved name before removing and sends `CancelProject`; `Holds::hold` sends `TransferLock(key, true)` and `HoldGuard::drop` false (updating `boot_resume_skips_a_held_key`, `be/flows/tests.rs:1536`).
7. **Gate** (`be/sessions/recovery.rs`): `admit_user(&GateView)` and `admit_session(&GateView, &SessionKey)` with Tauri's rules (user launch/restart refused outside `Healthy`, no exception; `Paused` gets `"the session server's recovery is paused"`; others `Unavailable("the session server is recovering")`; `admit_session`: Healthy admits, Paused refused, a settled key admitted, an in-flight key admitted in `Resuming`).
   Checks at the `Backend` entry points `session_launch`, `session_restart` (`admit_user`), `session_terminate` (`admit_session` for the close only). **Terminate always persists the terminated flag and sends `Cancel` first and drops its `require_up()`.** Update `every_action` (`be/sessions/tests.rs:63-81`) and the callers
   at `:341, :435, :457, :469, :683`, `be/real_tests.rs:642`; add `terminate_while_the_server_is_down_persists_the_flag_and_cancels`; keep `terminate_persists_the_flag_before_closing_the_pane` unchanged.
8. **`wait_for_sessions`** (`be/real.rs:1178-1184`): resolves when the worker queue is run, the snapshot `seq >= 1`, and the published phase is `Healthy | AwaitHeadroom | Paused` (5 ms poll, 30 s cap; no host: at once). Test: a launch right after it is admitted.
9. **Contract.** Real `Subject` (`be/real_tests.rs`): `SwitchHeadroom` test double (generous snapshot or `commit_avail: 0, phys_avail: 0`), build with `SessionTuning { recovery: Some(zero_backoff), headroom: Some(switch) }` (`zero_backoff`: every `Duration` zero, `resume_concurrency: 1`), and
   `with_crash_server(|starved| { set switch; fake_host.crash("test crash") }, || short sleep)`. Move cases 3, 4, 5, 7, 8 from the mock-only list into the macro (`launches: #[cfg(windows)]`), add case 6 `a_launch_right_after_boot_is_admitted` as a real-only test in `be/real_tests.rs`. The remaining unit tests of `04` Tests (boot, death, user restart, gate, resume-now/focus/start-fresh,
   hold, remove_project) are written in the steps above.
10. Update module docs and the existing tests named in `04` ("Existing tests updated").

## Validation

Run the environment preamble from `000-prompt.md`, then:

```bash
cargo test -j 4 -p keitora-core
cargo test -j 4 -p keitora-ui-backend
cargo test -j 4 -p keitora-ui-backend-real
cargo test -j 4 -p keitora-gpui
cargo clippy -j 4 --workspace --all-targets -- -D warnings
pwsh scripts/cross-check.ps1 -Target linux -Clippy
```

Run the real-backend suite at least twice to catch timing flakes (`cargo test -j 4 -p keitora-ui-backend-real -- --test-threads 4`).

## Commit message

```
feat(gpui): recover the session server and resume its sessions

Run the shared recovery machine over the real backend's session server on
the session worker: a death restarts the server with backoff and the memory
gate, relaunches the live sessions each resuming, and reports every phase
through daemon_recovery and the recovery event. Boot resume goes through
the same machine. Restart, shutdown, terminate, project removal and
transfer holds feed the machine, user launches are gated while recovering,
and resume-now, focus and start-fresh now act. Terminate persists its flag
even when the server is down.

Co-Authored-By: Claude Opus 5.5 <noreply@anthropic.com>
```

## Risks / notes

- **Deadlocks:** no worker job may wait on the driver; `on_worker` never runs on the session worker; `daemon_restart` runs on the caller's thread. Transfer threads are the documented exception (they close panes and write the store under the transfer hold; the store is behind a `Mutex`).
- Serial resumes cost up to `SEEN_CAP` plus `EARLY_EXIT_WINDOW` each; report it.
- `Server.epoch` and the new generation are separate counters; do not conflate.
- The generation is bumped *before* the event is sent, or every resume is skipped.
- Contract cases 4 and 7 allow `Reconciling` and `AwaitHeadroom` anywhere between the named phases; assert a subsequence.
- Likely largest and riskiest stage. If it must be split, split after step 5 (executor and runner tested through a recording handle) and before the inputs and gate, keeping each commit green; say so in the commit message.
