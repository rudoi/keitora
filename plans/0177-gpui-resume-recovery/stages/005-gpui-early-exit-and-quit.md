# 005 - Early exit, the fallback, `Seen::Gone` and agent quit

## Goal

Detect an agent that exits right after a Resume or Continue (the pane's shell ends with it) and relaunch one step weaker on a fresh pane with a notice; return at once when a pane never appears
(`Seen::Gone`); and notice an agent the user quit, so neither recovery nor boot resumes it. Prove with a real-server test that herdr drops a pane once its shell ends.

## Design docs

`03-gpui-resume.md` sections 5, 6, 9 and the matching tests; `proposal.md` section 5 (early exit, agent quit).

## Prerequisites

Stage 4 (the store, `agent_for` with `Agent { exe, decision, first }`, `LaunchResult`, `FakeHost::remove_pane`, the early-exit modelling in `FakeHost` and the sandbox fake's exit code 1).

## Implementation

Paths: `be/` = `gpui/backend-real/src/`.

1. **Gating real-server test first** (`crates/keitora-sandbox-fake/tests/real_server.rs`; runs only with `KEITORA_TEST_HERDR_BIN`, in a temp sandbox with `HERDR_*` cleared, server stopped at the end):
   - `a_pane_leaves_the_list_once_its_agent_exits`: rig, create a pane, run `claude.exe --resume <missing id>` through `SandboxServer::run_agent`, poll `server.list()` (up to 10 s, every 100 ms) until the pane is absent.
   - `a_missing_resume_falls_back_to_a_fresh_pane_end_to_end`: pane 1 runs `claude --resume <missing>` and disappears; pane 2 is created and runs `claude` fresh, is seen running; a transcript exists in the sandbox Claude folder for the pane's cwd.
   - **Run them locally** exactly as `000-prompt.md` describes (a built fork in `KEITORA_TEST_HERDR_BIN`, temp sandbox, `HERDR_*` unset, never the user's herdr), and record the result in the commit body. If the first fails (herdr keeps the pane), **stop**: early exit falls back to
     case (b) only, read from the pane's processes; tell the orchestrator and adjust steps 3 and 4 of this stage before continuing. If `KEITORA_TEST_HERDR_BIN` is unavailable, say so in the commit body: the design is then unproven by a real server and the orchestrator must be told.
2. **`Seen::Gone`** (`be/sessions/pane_io.rs`). Failing test first (`be/sessions/tests.rs`): with a `FakeHost` whose pane is absent, `wait_seen` returns `Seen::Gone` without waiting `SEEN_CAP`. Then: `Seen::Gone` (`host.list()` succeeded and lacks the pane);
   `wait_seen(io, host: Option<&dyn SessionHost>, pane, exe, cap)` polls `host.list()` first when `host` is `Some`; an `Err` is "unknown" and falls through to `seen(..)`; `wait_runs` (used by `be/flows/agent_update.rs:207`) passes `None` and counts `Gone` as not running.
   Add `pub(crate) const EARLY_EXIT_WINDOW: Duration = if cfg!(test) { 200 ms } else { 2 s };` and `fn watch_window(host, pane, window) -> bool` (polls `host.list()` every `SEEN_POLL`; a `list()` error keeps polling, never an exit).
3. **Fallback** (`be/sessions/mod.rs`). Failing tests first (Windows-gated, with `FakeHost` projects dir): a registry id whose transcript is missing and `--continue` with no transcript exits early -> relaunch `Fresh` on a new pane, `fell_back = true`, notice `(Fresh, true)`, stored id untouched;
   a `Resume` whose transcript is removed after resolve falls back to `Continue` then `Fresh`; an ordinary Fresh launch waits no window (elapsed under `EARLY_EXIT_WINDOW`); a Codex update screen (the existing `watch_prompt`) is not an exit and skips the fallbacks.
   Then: `Sessions::run_agent` returns `Ran::{ Up(Launched), Exited }` (`Exited` for the pane seen then missing within the window, or `Seen::Gone`, when the decision is not `Fresh`; a `Fresh` `Gone` keeps "the pane never ran <exe>", now at once; `NoPids | Others` keep `LaunchSeen`);
   `launch_steps` becomes a loop: on `Exited` close (ignore the result), `next_fallback(&decision)` (`None` -> today's error), close the binding, `reset_hook` (sandbox only; on live: close then create), `host.create`, **re-vet the exe** (`guard.vet_exe(&agent.exe)`, the `VettedExe` was consumed), run the weaker decision;
   never clear the stored id; `fell_back = decision != first`. `LaunchResult.fell_back` feeds the notice rule from stage 4 (`fell_back || outcome != Fresh`).
4. **Agent quit** (`be/sessions/mod.rs`, `be/poll.rs`, `be/real.rs`). Failing tests first: `FakeHost::remove_pane` then `check_quit` clears `live`, unbinds and sends `SessionsChanged`; a `list()` error changes nothing; a rebound pane (generation changed) or a changed server epoch is not a quit;
   a quit session is not in `FlagStore::flags().to_resume()`; a later Restart still resumes. Then `Sessions::check_quit(self: &Arc<Self>, s: &Arc<State>)` as in `03` section 6 (captures `(b.gen, epoch)` per non-pending binding, one `host.list()`, `write_flags(.. live = false ..)` keeping `terminated`).
   Scheduling: `Poller::spawn` gains `after_tick: Option<Arc<dyn Fn() + Send + Sync>>` called at the end of each tick; `RealBackend` builds it, when it has sessions, from a clone of the session worker's sender, queuing `check_quit` unless one is already queued (an `AtomicBool` guard). A test drives the hook once to prove it
   queues exactly one job at a time; `poll_sessions_once` does not call it; other tests call `check_quit` through `sessions_for_test`.
5. Update the module doc and any pinned tests that assumed an immediate "never ran" error.

## Validation

Run the environment preamble from `000-prompt.md`, then (the real-server tests need the extra variable described there; run them once with it set):

```bash
cargo test -j 4 -p keitora-ui-backend-real
cargo test -j 4 -p keitora-ui-backend
cargo test -j 4 -p keitora-sandbox-fake
cargo test -j 4 -p keitora-sandbox-fake --test real_server -- --nocapture   # with KEITORA_TEST_HERDR_BIN set to a built fork, in the temp sandbox environment
cargo clippy -j 4 --workspace --all-targets -- -D warnings
pwsh scripts/cross-check.ps1 -Target linux -Clippy
```

## Commit message

```
feat(gpui): fall back when a resumed agent exits early and notice a quit agent

Detect an agent that exits right after a resume or continue by watching
the pane list, and relaunch one step weaker on a fresh pane with a
fell-back notice, leaving the stored id alone. A pane that never appears
now returns at once. A periodic session-worker job notices a pane the user
quit and clears its live flag so it is not resumed. Real-server tests
prove herdr drops a pane once its shell ends.

Co-Authored-By: Claude Opus 5.5 <noreply@anthropic.com>
```

## Risks / notes

- Timing: the window applies only after a Resume or Continue; `EARLY_EXIT_WINDOW` is 200 ms under test. Keep the fake deterministic; never rely on real sleeps beyond the window.
- A `list()` error is "unknown", never "quit" and never "exit".
- The quit job must run on the session worker (not the general poll worker) and must never wait on anything the driver owns (see stage 6 deadlock rules).
- If the pane-leaves-list test fails against a real herdr, this stage's design changes (case (b) only): stop and report before implementing steps 3 and 4.
