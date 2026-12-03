# 0177 / 02 — Backend surface, mock semantics and the contract

Source: `proposal.md` revision 5, section 3, plus the Backend methods `recovery_focus` and
`recovery_start_fresh` of section 9 and their contract cases.
Paths are repo-relative. `be/` means `gpui/backend-real/src/`, `app/` means `gpui/app/src/`,
`term/` means `gpui/terminal/src/`.

## Goal

Give the `Backend` seam what resume and recovery need, and define it first on the mock and the
contract so the real backend (03, 04) and the app (05) are built against tested semantics:

1. A new event `Event::ResumeNotice`.
2. Resume semantics in the mock: one conversation per worktree.
3. Two new per-pane Backend calls, `recovery_focus` and `recovery_start_fresh`.
4. A contract `Subject` that can crash its server, and six plus two new contract cases.

## Context it depends on

- `01-shared-extractions.md`: `keitora_core::resume::ResumeOutcome`. The `gpui/backend` and
  `gpui/model` crates do **not** depend on `keitora-core` (`gpui/backend/Cargo.toml`,
  `gpui/model/Cargo.toml` have no such dependency), so this doc adds a model-side mirror type.
- `03-gpui-resume.md` (real resume, emits the notice; `FakeHost` changes the real contract needs).
- `04-gpui-recovery.md` (real recovery, `recovery_focus` / `recovery_start_fresh` on the machine,
  `with_parts` injection point).
- `05-app-and-pane-ui.md` (routes the event, uses the two calls).

## Files

Create: none.

Edit:
- `gpui/model/src/types.rs`: add `ResumeOutcome` (new) next to `RecoveryPhase` (`:457`).
- `gpui/backend/src/backend.rs`: `Event` (`:88-136`) gains `ResumeNotice`; the `Backend` trait gains
  `recovery_focus` and `recovery_start_fresh` after `recovery_resume_now` (`:446-448`).
- `gpui/backend/src/mock.rs`: conversations (`launch` `:1275-1325`, `session_launch` /
  `session_restart` `:4012-4035`), the recovery walk (`daemon_restart` `:1436-1481`,
  `tick_recovery` `:2267-2325`, `resume_now` `:2663-2695`, `set_recovery` `:3683`), the new actions
  (`ActionKind` `:140-200`, `Action` `:228-360`, the mapping `:390-433`), the new trait methods
  (next to `recovery_resume_now` `:4488-4493`), a new public `crash_server`.
- `gpui/backend/src/mock_tests.rs`: the tests that pin a launch or restart's exact events.
- `gpui/backend/src/contract.rs`: `Subject` (`:60-71`), `Subject::new` (`:72-88`), the new cases,
  the `backend_contract!` macro (`:1366-1500`).
- `gpui/backend/src/lib.rs`: the mock subject (`:62-75`).
- `gpui/backend-real/src/real_tests.rs`: the real subject (`:13-60`, it builds `Subject { .. }` by
  struct literal at `:42`, not through `Subject::new`).
- `gpui/backend-real/src/real.rs`: the two new trait methods (04 implements them).
- `gpui/app/src/store.rs`: `route_event` (`:265-302`) gains an arm (05 owns the behaviour).

## Design

### 1. `Event::ResumeNotice`

```rust
// gpui/model/src/types.rs (new)
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[serde(rename_all = "lowercase")]
pub enum ResumeOutcome { Resumed, Continued, Fresh }

// gpui/backend/src/backend.rs, in `Event`
/// `pty://resume/<project>/<worktree>`: how a launch came back.
ResumeNotice { project: String, worktree: String, outcome: ResumeOutcome, fell_back: bool },
```

`project` is the resolved project name (the same namespace as `Event::AgentUpdatePrompt`,
`backend.rs:131-135`). The real backend maps `keitora_core::resume::ResumeOutcome` to this type.

Consumers (owned by 05, listed here so nothing is missed):
- `route_event` (`app/store.rs:265-302`) matches events exhaustively, so it gains an arm
  `Event::ResumeNotice { .. } => (vec![], vec![])` (the pane overlay store reads it itself, like the
  `Event::TransferProgress(_)` arm at `:296-299`).
- The pane overlay store's event handler (`app/pane_overlay_store.rs:122`, `fn event`) gains an arm
  that carries the notice to the pane.
- The model's `TransferEvent::ResumeNotice { key, fell_back }` (`gpui/model/src/transfer.rs:167-170`,
  reducer `:369-378`) is fed from the same event: the store builds `transfer_key(project, worktree)`
  and calls `transfer_reduce` with `TransferEvent::ResumeNotice { key, fell_back }`. The reducer acts
  only when `fell_back` is true and the entry is a Codex transfer in `Restarting` with result
  `Imported`.

### 2. When a notice is emitted

Decided rule (the one the Tauri app uses): the backend emits
`Event::ResumeNotice` for a launch when `fell_back || outcome != Fresh`. A plain fresh start that did
not fall back emits **no event**, as in Tauri (`src-tauri/src/backend/herdr/mod.rs:1137-1160`) and as
React shows no line for it (`src/lib/resumeNotice.ts:88-94`).

Ordering: the event is emitted **after** `Event::SessionsChanged` and `Event::WorktreesChanged` of the
same launch (it reports the result of a launch that has already settled; decided).

### 3. Mock semantics: one conversation per worktree

Add to the mock's state (`gpui/backend/src/mock.rs`, the struct that holds `projects`, `recovery`,
`events`): `conversations: HashMap<(String, String), u64>` keyed by (resolved project, worktree) and a
counter `next_conversation: u64`.

On `launch(resolved, worktree, restart)` with the `fresh` flag now passed down (`session_launch` and
`session_restart` currently ignore `fresh`: `mock.rs:4012-4035`; change `st.launch(&p, &w, false)` to
`st.launch(&p, &w, false, fresh)` and the restart's to `st.launch(&p, &w, true, fresh)`):
- `fresh == false` and the worktree has a conversation: outcome `Resumed`; notice emitted.
- `fresh == false` and no conversation yet: a conversation is created; outcome `Fresh`; no notice
  (rule in section 2).
- `fresh == true`: the conversation is replaced by a new one; outcome `Fresh`; no notice (section 2).
- `terminate` does not forget the conversation (a later launch resumes it).
- A recovery resume (the `tick_recovery` `Resuming` arm, `mock.rs:2288-2322`) follows the same rule
  with `fresh == false`, and with `fresh == true` for an item that `recovery_start_fresh` marked.

The existing mock tests that pin exact events are updated:
- `gpui/backend/src/mock_tests.rs:494-507`: `session_launch("my-game","main",true)` now replaces the
  conversation (no notice by section 2, so its `[SessionsChanged, WorktreesChanged]` assertion at
  `:505-508` is unchanged; add an assertion that no `ResumeNotice` was drained).
- `mock_tests.rs:533-545` (`restart_bumps_the_generation_and_clears_worktree_health`): the worktree
  `proj-core/bravo` already has a session; the first restart with `fresh=false` creates its conversation
  (no notice), so `ev[1..]` stays `[SessionsChanged, WorktreesChanged]`. Add a second restart in a new
  test to cover `Resumed`.
- `mock_tests.rs:521-526`, `:2395` launch without pinning events; check they still pass, no change
  expected.
- Search for any other pin: `grep -n "WorktreesChanged" gpui/backend/src/mock_tests.rs` and re-run the
  whole `keitora-ui-backend` suite.

### 4. Mock recovery for `crash_server`, `recovery_focus`, `recovery_start_fresh`

The mock's existing walk (`daemon_restart` then `tick_recovery`: Restarting, Resuming, Healthy) stays.
Add:

- `pub fn crash_server(&self, starved: bool)` (new, on `MockBackend`, in the style of `set_session`
  `mock.rs:3316`). It flips the server down and builds the recovery queue like `daemon_restart` does
  (`mock.rs:1436-1481`, which queues every session that is not `Offline`), with these differences:
  the phase is `Down` first (emit `Event::DaemonStatus` with `DaemonState::Disconnected` and
  `Event::DaemonRecovery` phase `Down`, `seq += 1`); a following tick moves to `Restarting`, then the
  existing `Resuming` and `Healthy` arms. With `starved == true` the phase after `Down` is
  `AwaitHeadroom` with `can_resume_now = true` and the queue items `Queued`, and **no tick advances
  it**; only `recovery_resume_now` (existing `resume_now`, `mock.rs:2663-2695`, which sets every
  queued item `Resuming` and the phase `Resuming`) or `recovery_focus` moves on. This is new code:
  see Findings, item 2.
- `recovery_focus(project, worktree)`: if the key is in the queue and not `Resuming`, move it to the
  front, mark it `Resuming` (the others stay `Queued`/`Suspended`), set phase `Resuming`,
  `seq += 1`, emit `Event::DaemonRecovery`. The next tick settles only `Resuming` items (change the
  `Resuming` arm of `tick_recovery`, which today takes the whole queue, to take only items in state
  `Resuming`, and to return the phase to `AwaitHeadroom` when queued items remain and the run was
  started by focus). An unknown key is a no-op returning `Ok(())`.
- `recovery_start_fresh(project, worktree)`: as `recovery_focus`, and the item is resumed with
  `fresh == true` (its conversation is replaced, outcome `Fresh`). Returns `true` when a queue entry
  existed that was not `Resuming`; `false` otherwise.
- Resumed items count in `recovery.resumed`, are pushed to `recovery.settled`, and a `ResumeNotice`
  is emitted per section 3 for each.

New `Action` variants (add at the three sites `mock.rs:190-191`, `:350-351`, `:430`):
`RecoveryFocus { project, worktree }` and `RecoveryStartFresh { project, worktree }`.

### 5. The two Backend methods

```rust
// gpui/backend/src/backend.rs, after recovery_resume_now (`:446-448`)
/// `recovery_focus`: the user focused this session's pane; resume it now, ahead of the queue.
fn recovery_focus(&self, project: &str, worktree: &str) -> BackendFuture<()>;
/// `recovery_start_fresh`: resume this queued session as a new conversation. `false` (nothing
/// done) when recovery holds no entry for it that is not already resuming; the caller then restarts
/// it fresh the ordinary way (`session_restart(.., true)`).
fn recovery_start_fresh(&self, project: &str, worktree: &str) -> BackendFuture<bool>;
```

`RealBackend` implements both in 04. The two implementors of `Backend` are `MockBackend`
(`gpui/backend/src/mock.rs:3816`) and `RealBackend` (`gpui/backend-real/src/real.rs:1291`); no other
type implements it.

### 6. Contract `Subject`

`Subject` (`gpui/backend/src/contract.rs:60-71`) gains two optional capabilities:

```rust
/// Crash the backend's own server now (`starved`: with memory too low to restart until the user
/// says so). `None` for a backend with no server of its own.
pub crash_server: Option<Box<dyn Fn(bool)>>,
/// Let recovery move one step (the mock: its tick; the real backend: a short sleep, its driver
/// runs on its own thread).
pub step_recovery: Box<dyn Fn()>,
```

`Subject::new` (`:72-88`) sets `crash_server: None` and `step_recovery: Box::new(|| {})`. A builder
`Subject::with_crash_server(self, crash: Box<dyn Fn(bool)>, step: Box<dyn Fn()>) -> Subject` sets
both. Every constructor is updated:
- `gpui/backend/src/lib.rs:67` (mock): `crash_server` calls `mock.crash_server(starved)`, `step` calls
  `mock.tick()` (`mock.rs:3144`).
- `gpui/backend-real/src/real_tests.rs:42` (real, struct literal): add both fields. The real
  `crash_server` closure calls `FakeHost::crash("test crash")` (`be/sessions/fake.rs:109`) on the
  `Arc<FakeHost>` the subject built (`real_tests.rs:28`), after setting a shared switch so the
  injected headroom source answers "starved" or "plenty". The real backend is built with
  `RealBackend::with_parts(.., SessionTuning { recovery: Some(zero_backoff), headroom: Some(switch) })`
  (04 defines `SessionTuning`; `zero_backoff` is `RecoveryParams` with every `Duration` zero except
  `resume_concurrency: 1`). The switch is a new test double `SwitchHeadroom` (in `real_tests.rs`)
  that returns a generous `HeadroomSnapshot` or one with `commit_avail: 0, phys_avail: 0`.
- Every other `Subject` constructor: only those two exist (`grep -rn "Subject::new\|Subject {"
  --include=*.rs gpui` finds `lib.rs:67` and `real_tests.rs:42`; `FlowsSubject`, `SettingsSubject`,
  `UpdatesSubject` are different types).

### 7. The new contract cases

All eight are new `pub fn <name>(make: Make)` in `gpui/backend/src/contract.rs`, registered in the
`backend_contract!` macro with `$(#[$launch])?` so they run on the real backend only under
`launches: #[cfg(windows)]`. Each starts with
`let s = make(&World::standard()); let b = &*s.backend; if !connected(b) { return; }` (the pattern of
`launch_terminate_restart_follow_the_mock`, `contract.rs:358-367`) and uses `(p, w) = ("proj-core",
"alpha")`. Cases 4 to 8 also `let Some(crash) = &s.crash_server else { return };`. The real backend
meets them with the Claude fake (the registry CLI of `proj-core/alpha` is Claude). Helpers (new):
`notices(&[Event]) -> Vec<(ResumeOutcome, bool)>` (the `ResumeNotice`s drained, in order, as
`(outcome, fell_back)`); `until_recovery(s, pred)` which loops calling `(s.step_recovery)()` and
`block_on(b.daemon_recovery())` up to 400 times and panics with the last snapshot if `pred` never
holds.

1. `a_restart_resumes_the_launch_conversation`: `session_launch(p,w,false)`, drain events,
   `session_restart(p,w,false)`; the drained events hold exactly one notice `(Resumed, false)`.
2. `fresh_starts_a_new_conversation_and_the_next_restart_resumes_it`: launch, then
   `session_restart(p,w,true)` (no notice, section 2), then `session_restart(p,w,false)`: one notice
   `(Resumed, false)`. Assert **the row is cleared** right after the Fresh restart (on the real backend through
   `sessions_for_test().resume_store().row(..)`: `session_id` is `None` and `cleared_id` is the old id; on the mock, that
   the conversation was replaced), and that the **next** Restart reads `Resumed` with the **new** conversation (on the
   real backend the resumed id equals the new transcript's id; see `03-gpui-resume.md` Tests).
3. `a_terminated_session_is_not_resumed_by_recovery`: launch alpha and bravo, `session_terminate(p,
   "bravo")` (restarting it is refused, `BackendError::Invalid`, already pinned by
   `launch_terminate_restart_follow_the_mock`, `contract.rs:392-396`; the new part is the following),
   `crash(false)`, `until_recovery(Healthy)`: the final snapshot has `resumed == 1` and its `settled`
   holds alpha only; no notice names bravo; `session_row(b, "bravo")` is `Offline` and
   `terminated(b, "bravo")` is true.
4. `a_server_crash_is_recovered_and_its_sessions_resumed`: launch alpha and bravo, subscribe, `crash(false)`,
   `until_recovery(Healthy)`. Assert: the `Event::DaemonRecovery` phases seen, in order, contain
   `Down, Restarting, Resuming, Healthy` as a subsequence (the real machine may also pass
   `AwaitHeadroom` and `Reconciling`, both allowed anywhere between); the final `daemon_recovery()`
   has `phase == Healthy`, `resumed == 2`, `failed == 0`, an empty queue, and equals (field for
   field) the last `Event::DaemonRecovery` payload; two notices `(Resumed, false)` were emitted (one
   per session).
5. `resume_now_ends_a_memory_wait`: launch alpha, `crash(true)`; `until_recovery(phase ==
   AwaitHeadroom && can_resume_now)`; `block_on(b.recovery_resume_now())`; `until_recovery(Healthy)`;
   `resumed == 1`. (The real machine waits in `AwaitHeadroom` until `UserResumeNow`, `machine.rs:1403-1407`.)
6. `a_launch_right_after_boot_is_admitted`: this case is about the *real* backend's boot episode, so
   it is a real-backend test in `gpui/backend-real/src/real_tests.rs`, not a macro case: build the
   subject (which already calls `wait_for_sessions`, `real_tests.rs:34`), then immediately
   `session_launch(p,w,false)` must be `Ok` (the boot episode has settled; 04's gate). The mock has no
   boot episode, so the macro registers no mock counterpart. (This is the one place the proposal's
   "contract case 6" is implemented outside the shared macro.)
7. `recovery_focus_resumes_a_queued_session_first`: launch alpha and bravo, `crash(true)`,
   `until_recovery(AwaitHeadroom)`; `block_on(b.recovery_focus(p, "bravo"))`; `until_recovery(bravo in
   settled)`; at that moment alpha is still in the queue (`Queued`). Then `recovery_resume_now()` and
   `until_recovery(Healthy)`. (Why a queued key and not a suspended one: the contract does not stage a gate park; decided.)
8. `recovery_start_fresh_resumes_it_fresh`: launch alpha, `crash(true)`, `until_recovery(AwaitHeadroom)`;
   `block_on(b.recovery_start_fresh(p, w))` returns `true`; `until_recovery(Healthy)`; no notice is emitted for the fresh resume (section 2); the row is cleared (`session_id` `None`, `cleared_id` the old
   id) before the next observation; the **next** `session_restart(p,w,false)` emits `(Resumed, false)` with the new
   conversation; a second `recovery_start_fresh(p, w)` returns `false`.

`recovery_is_quiet_without_a_server` (`contract.rs:301-312`) and
`launch_terminate_restart_follow_the_mock` (`:354-417`) must keep passing unchanged.

## Tests

- Mock unit tests (`gpui/backend/src/mock_tests.rs`): first launch emits no notice; second restart
  emits `(Resumed, false)`; `fresh=true` then restart emits `Resumed`; `terminate` then launch emits
  `Resumed`; `crash_server(false)` walks `Down, Restarting, Resuming, Healthy` with ticks and settles
  both sessions; `crash_server(true)` stays in `AwaitHeadroom` across ticks until `recovery_resume_now`;
  `recovery_focus` resumes only the focused key; `recovery_start_fresh` returns `true` then `false`
  and replaces the conversation.
- The eight contract cases above, on the mock always, on the real backend under `launches:
  #[cfg(windows)]`.
- `route_event` has an arm for `ResumeNotice` (a compile-time guarantee; add a unit test in
  `app/src/store.rs` that routes one and expects `(vec![], vec![])`).

## Out of scope

- The real backend's implementation of notices, `recovery_focus`, `recovery_start_fresh` (03, 04).
- The app's rendering of the notice and the per-pane recovery UI (05).
- A Backend call for `Observed` busy lists (`Event::Observed` of the machine is fed only where a call
  matches; none does here).

## Open items

None. Decided as chosen in the first draft: no notice for a plain Fresh outcome (the Tauri rule); `ResumeNotice`
is emitted after `WorktreesChanged`; the contract stages a queued key in `AwaitHeadroom` for cases 7 and 8 (a
Suspended key is covered by model, mock and app tests); `recovery_start_fresh` returns `BackendFuture<bool>`; the
`Subject` has `crash_server: Option<Box<dyn Fn(bool)>>` and a `step_recovery` closure whose mock version is the
full `MockBackend::tick()`.

## Findings for the planner

All resolved.

1. Resolved: follow Tauri. A plain Fresh start emits no `ResumeNotice` (`src-tauri/src/backend/herdr/mod.rs:1155-1160`;
   React shows no line, `src/lib/resumeNotice.ts:92`). Cases 2 and 8 assert that the row is cleared and that the
   **next** Restart reads `Resumed` with the new conversation. The proposal's section 3 and section 9 wording
   ("ResumeNotice reads Fresh") is corrected.
2. Resolved: the mock's waiting phase (`AwaitHeadroom` with `can_resume_now`) is new code, accepted (section 4).
3. Resolved: both `Subject` constructors are updated (`gpui/backend/src/lib.rs:67` through `Subject::new`;
   `gpui/backend-real/src/real_tests.rs:42` by struct literal).
4. Resolved: the new `step_recovery` closure advances the mock's recovery inside a contract case.
5. Resolved: the mock tests that pin exact events are `mock_tests.rs:494-507` and `:533-545`; both are handled in
   section 3.
6. Citation drift corrected: `mock.rs:4013-4035` is `:4012-4035`; the `Subject` struct is `:60-70`, its impl
   `:72-88`. The files this doc cites (`gpui/backend/`, `gpui/model/`, `gpui/app/src/store.rs`,
   `gpui/backend-real/src/real_tests.rs`) are unchanged by the rebase onto `a964a585`; the `real.rs` lines this doc
   mentions are the new ones (see 04).
