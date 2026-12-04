# 003 - Backend surface, mock semantics and the contract cases

## Goal

Give the `Backend` seam what resume and recovery need, defined first on the mock and the contract: `Event::ResumeNotice`, one conversation per worktree in the mock,
the mock's `crash_server` with a waiting phase, `recovery_focus` and `recovery_start_fresh`, and the new contract case functions. The real backend gets only
compile-level stubs; the app gets only the `route_event` arm. Every commit stays green.

## Design docs

`02-backend-surface-and-contract.md`, all sections (1 to 7 and Tests).

## Prerequisites

Stages 1 and 2 done (this stage does not call into core; the real backend maps `ResumeOutcome` later). `gpui/backend` and `gpui/model` do not depend on `keitora-core`, so the notice type
is a model-side mirror.

## Implementation

Paths: `be/` = `gpui/backend-real/src/`, `app/` = `gpui/app/src/`.

**Contract-case policy chosen: each case joins the shared `backend_contract!` macro in the stage that makes the real backend pass it** (cases 1 and 2 in stage 4; 3, 4, 5, 7, 8 in stage 6;
case 6 is a real-only test in stage 6). This stage defines every case function and runs it on the mock through a mock-only registration, so nothing is untested and no case ever fails on the real backend.

1. **Failing tests first (mock).** In `gpui/backend/src/mock_tests.rs` add: first launch emits no `ResumeNotice`; restart after a launch emits `(Resumed, false)`; `session_restart(.., true)` then
   `session_restart(.., false)` emits `Resumed`; `terminate` then launch emits `Resumed`; `crash_server(false)` walks `Down, Restarting, Resuming, Healthy` across ticks and settles both sessions;
   `crash_server(true)` stays in `AwaitHeadroom` (with `can_resume_now`) across ticks until `recovery_resume_now`; `recovery_focus` resumes only the focused key; `recovery_start_fresh` returns
   `true` then `false` and replaces the conversation. They fail to compile first (missing types); add the types in step 2 and watch them fail on behaviour.
2. `gpui/model/src/types.rs`: `ResumeOutcome { Resumed, Continued, Fresh }` (derives and `serde(rename_all = "lowercase")` as in `02` section 1), next to `RecoveryPhase`.
3. `gpui/backend/src/backend.rs`: `Event::ResumeNotice { project, worktree, outcome: ResumeOutcome, fell_back: bool }` (doc: `pty://resume/<project>/<worktree>`); trait methods after `recovery_resume_now`:
   `fn recovery_focus(&self, project: &str, worktree: &str) -> BackendFuture<()>;` and `fn recovery_start_fresh(&self, project: &str, worktree: &str) -> BackendFuture<bool>;`.
4. `gpui/backend/src/mock.rs`:
   - State: `conversations: HashMap<(String, String), u64>` and `next_conversation: u64`. `launch(resolved, worktree, restart, fresh)`; `session_launch` and `session_restart` pass `fresh` (they ignored it at `:4012-4035`).
     Rules: `fresh == false` with a conversation: outcome `Resumed`, notice; without one: create it, outcome `Fresh`, no notice; `fresh == true`: replace it, `Fresh`, no notice. A notice is emitted only when
     `fell_back || outcome != Fresh`, **after** `SessionsChanged` and `WorktreesChanged`. `terminate` keeps the conversation. The recovery `Resuming` arm of `tick_recovery` follows the same rule.
   - `pub fn crash_server(&self, starved: bool)`: flips the server down and queues like `daemon_restart` does; emits `DaemonStatus` `Disconnected` and `DaemonRecovery` phase `Down` (`seq += 1`); the next tick goes
     `Restarting`, then the existing `Resuming` and `Healthy` arms. With `starved`, phase `AwaitHeadroom`, `can_resume_now = true`, items `Queued`, and **no tick advances it**; only `recovery_resume_now` or `recovery_focus` does.
   - `recovery_focus`: key queued and not `Resuming` -> front, mark `Resuming`, phase `Resuming`, `seq += 1`, emit; the `Resuming` arm of `tick_recovery` now settles only `Resuming` items and returns the phase to
     `AwaitHeadroom` when queued items remain after a focus-started run. Unknown key: `Ok(())`. `recovery_start_fresh`: as focus, resumed with `fresh == true`; `true` when an entry existed that was not `Resuming`, else `false`.
     Resumed items count in `recovery.resumed`, go to `recovery.settled`, and notice per the rule.
   - `Action`/`ActionKind` variants `RecoveryFocus { project, worktree }` and `RecoveryStartFresh { project, worktree }` at the three sites (`:190-191`, `:350-351`, `:430`).
5. Update pinned mock tests (`mock_tests.rs:494-507`, `:533-545`): add the assertion that no `ResumeNotice` was drained; re-run the whole `keitora-ui-backend` suite and `grep -n "WorktreesChanged" gpui/backend/src/mock_tests.rs` for other pins.
6. `gpui/backend/src/contract.rs`: add `Subject.crash_server: Option<Box<dyn Fn(bool)>>` and `Subject.step_recovery: Box<dyn Fn()>`; `Subject::new` sets `None` and a no-op; add the builder
   `Subject::with_crash_server(self, crash, step)`. Add helpers `notices(&[Event]) -> Vec<(ResumeOutcome, bool)>` and `until_recovery(s, pred)` (loop up to 400 times calling `(s.step_recovery)()` and
   `block_on(b.daemon_recovery())`; panic with the last snapshot). Add the case functions exactly as `02` section 7 (cases 1 to 5, 7, 8; case 6 is stage 6) with the standard prologue.
   `gpui/backend/src/lib.rs:67` (mock subject): `with_crash_server(|starved| mock.crash_server(starved), || mock.tick())`. Register the new functions as **mock-only** tests in `lib.rs` (plain `#[test]`s calling
   `contract::<case>(mock_make)`), not in the macro. `recovery_is_quiet_without_a_server` and `launch_terminate_restart_follow_the_mock` keep passing unchanged.
7. `be/real_tests.rs:42` (struct literal): add `crash_server: None, step_recovery: Box::new(|| {})`. `be/real.rs`: `recovery_focus` returns `Ok(())` and `recovery_start_fresh` returns `Ok(false)` (placeholders, replaced in stage 6;
   comment says so without naming a plan).
8. `app/store.rs` `route_event`: `Event::ResumeNotice { .. } => (vec![], vec![])` (in the "read these themselves" group); unit test: routing one yields `(vec![], vec![])`. Add a no-op arm for any other exhaustive
   `Event` match the compiler reports (the pane overlay store's `_ => {}` already covers it).

## Validation

Run the environment preamble from `000-prompt.md`, then:

```bash
cargo test -j 4 -p keitora-ui-model
cargo test -j 4 -p keitora-ui-backend
cargo test -j 4 -p keitora-ui-backend-real
cargo test -j 4 -p keitora-gpui
cargo clippy -j 4 --workspace --all-targets -- -D warnings
pwsh scripts/cross-check.ps1 -Target linux -Clippy
```

## Commit message

```
feat(gpui): add the resume notice event, mock conversations and recovery calls

Add Event::ResumeNotice and a model ResumeOutcome, give the mock one
conversation per worktree with Resumed/Fresh semantics, add a mock
crash_server with a memory-wait phase, and add recovery_focus and
recovery_start_fresh to the Backend. The contract gains a crash capability
and the new case functions, run against the mock. The real backend gets
placeholder implementations and the app routes the new event.

Co-Authored-By: Claude Opus 5.5 <noreply@anthropic.com>
```

## Risks / notes

- `mock_tests.rs` pins exact event lists; a changed order breaks other tests. Emit the notice last.
- The real `Backend` impl must compile with the new methods; the placeholders are replaced in stage 6 (the real `Subject` has no crash capability until then, so the macro cases that need one are not registered yet).
- Contract cases early-return when `crash_server` is `None`; none of them is registered for the real backend yet, so none early-returns there.
- `recovery_start_fresh` on the mock must not emit a notice for the fresh resume (plain Fresh rule); assert the conversation was replaced instead.
