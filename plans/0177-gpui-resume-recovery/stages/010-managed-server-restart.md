# 010 - Restart the managed server after a crash

## Goal

In mock runs with `--terminals managed` (the only runs that use the managed server), restart a crashed managed server through the shared driver, with its backoff and crash-loop limit, show the existing Recovering overlay while it is down, and verify against a real server whether scratch panes reconnect (with a close-and-reopen fallback).

## Design docs

`06-live-and-managed.md` section 2 and its managed tests; `proposal.md` section 10; `05` (`recovery_pane_message`, the Recovering overlay, stage 8).

## Prerequisites

Stage 2 (shared driver, handle, `Parked`), stage 8 (`recovery_pane_message`, `pane_recovery_state`, the Recovering overlay). Series 1 and stages 8 to 9 should be landed; this is the last stage.

## Implementation

Paths: `app/` = `gpui/app/src/`, `term/` = `gpui/terminal/src/`.

1. **Real-server verification first** (`crates/keitora-sandbox-fake/tests/real_server.rs`, runs only with `KEITORA_TEST_HERDR_BIN`, in a temp home with `HERDR_*` cleared and its own Job, the file's existing rig): `a_restarted_managed_server_lets_a_pane_source_reconnect`: `ensure` starts a managed server, a scratch pane source opens a pane on it,
   the server is killed, `ensure` (the call the executor will make) restarts it, and the test records whether the pane source reconnects. It asserts the chosen behaviour: attached again on its own, **or** (fallback) closing and reopening the scratch pane on the restarted server succeeds. Run it locally as described in `000-prompt.md` and record which branch held in the
   commit body; the app implementation in step 3 depends on the answer. If `KEITORA_TEST_HERDR_BIN` is unavailable, implement the fallback (close and reopen) and say so in the commit body.
2. **Executor, failing tests first** (`app/focus/managed_recovery.rs`, new; tests with an app-side double implementing the public `ManagedOps` (`term/managed.rs:344`; the terminal crate's own `Fake` is private)): a crash is noticed and the machine walks `Down` -> `Restarting` -> `Healthy` with `ensure` called once; a second death inside the breaker window uses the backoff; a crash loop reaches `Paused` and then
   today's stage error ("The terminal server failed: ..." with the panes shut down); `ExplicitStop` before the stop: no restart; `ensure` failing its build gate ends in `Paused` through backoff. Implement `ManagedExecutor`: `start_server` = `managed::ensure(&home, &RealOps, &judge_bundled)` returning `ServerInstance { pid, start_time: <counter from 1> }` and starting a new exit watch
   (an `Err` from `ensure`, including a failed build gate, is a start failure the machine backs off on); `sample_headroom` = `SystemHeadroom`; `reconcile` = `NewGeneration { to_resume: vec![] }`; `resume_runner` answers `None`; `notify` no-op; `emit` stores the snapshot in an app-side holder and notifies the shell.
3. **Death and quit wiring** (`app/focus/managed.rs`, `app/focus/mod.rs`, `app/main.rs`). `watch_exit` takes an `on_exit(Option<i32>)` callback instead of only posting on the one-shot channel: it bumps an app-side generation and sends `RecoveryHandle::death(DeathEvent { exit_code, signal: None, source: Child (Windows) | Adopted (unix), uptime, headroom_at_death: None, instance, detected_at }, generation)`.
   `ManagedQuit::stop_for_update` gains the handle and sends `ExplicitStop` before stopping the server (built at `app/main.rs:555`). `stop_installed` (a separate process) does not; if a running app's watcher sees that stop, `ensure` fails the build gate once the bundled build is gone and the backoff and crash-loop limit end it. Start the driver where the managed server comes up
   (`managed.rs::boot` after `watch_exit`) with `Parked::spawn(Box::new(ManagedExecutor { .. }))` and `ResumeDispatch::Threads`. After `Paused`, `server_exited` runs unchanged.
4. **Overlay, failing component tests first** (`app/focus/tests/`): while the managed machine is neither `Healthy` nor `Paused`, every pane reads `DaemonState::Disconnected` and `PaneRecovery::Recovering` with the message `recovery_pane_message` gives for the managed snapshot's phase (`Restarting` and `Reconciling`: the "herdr is restarting" text; `Down` and `AwaitHeadroom` with no item: the "Waiting for memory" text), no Start fresh
   button (no queue item), then Running at `Healthy`. Implement per the step-1 result: if the pane source reconnects, rely on `next_pane_status` re-attaching a waiting pane when recovery lets go (`term/pane_status.rs:128-135`); otherwise, when the machine returns to `Healthy`, the shell closes and reopens the scratch panes through the existing `TerminalPane::relaunch` path.

## Validation

Run the environment preamble from `000-prompt.md`, then:

```bash
cargo test -j 4 -p keitora-gpui
cargo test -j 4 -p keitora-terminal
cargo test -j 4 -p keitora-core
cargo test -j 4 -p keitora-sandbox-fake
cargo test -j 4 -p keitora-sandbox-fake --test real_server -- --nocapture   # with KEITORA_TEST_HERDR_BIN set to a built fork, in the temp sandbox environment
cargo clippy -j 4 --workspace --all-targets -- -D warnings
pwsh scripts/cross-check.ps1 -Target linux -Clippy
```

## Commit message

```
feat(gpui): restart the managed terminal server after a crash

Run the shared recovery driver over the managed terminal server in mock
runs: a crash restarts it through the same build gate with backoff and a
crash-loop limit, panes show the recovering overlay meanwhile, and an
update-time quit never restarts it. A real-server test records whether pane
sources reconnect to a restarted server, and the app follows the result.

Co-Authored-By: Claude Opus 5.5 <noreply@anthropic.com>
```

## Risks / notes

- The managed server may be shared with a running Keitora in unusual setups; tests must use a temp home and never touch the user's herdr. `--stop-managed-server` runs in another process and cannot send `ExplicitStop`.
- The "panes come back by themselves" claim is unproven until step 1 runs; do not assume it.
- On unix the death source is `Adopted` (the poll watcher cannot read an exit code); compile-check with the linux cross-check.
- A real-backend run has one server (the session host), already recovered in stage 6; this stage affects only `--terminals managed` mock runs.
