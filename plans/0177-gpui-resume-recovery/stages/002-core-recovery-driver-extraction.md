# 002 - Extract the recovery driver and handle into `keitora_core::recovery::driver`

## Goal

Move the host-neutral recovery driver, the handle that feeds it, and the gate view out of the Tauri app into
`keitora_core::recovery::driver`, so the GPUI backend (and the managed server) can run the shared `RecoveryMachine`. The Tauri app adapts with
no behaviour change.

## Design docs

`01-shared-extractions.md` section B and C (the dry read and the fallback rule); `proposal.md` section 2.

## Prerequisites

Stage 1 (not a code dependency, but the sequencing rule is one extraction per commit and the Tauri suite is green after each).

## Implementation

Paths: `tauri/` = `src-tauri/src/backend/herdr/`.

1. **The dry read, first.** Read `tauri/recovery/driver.rs` (whole, about 1060 lines including tests) and `tauri/recovery/mod.rs` and list every dependency that is
   not already in `keitora-core` (`grep -n "^use\|crate::" tauri/recovery/*.rs`). Confirm the doc's list: imports, the `Recorder` trait, `FakeHeadroom`, test split, `controller()` returning the view.
   Record the result (one paragraph: what was found, whether it fit the doc's adjustments) for the commit message body. If the dry read finds
   **more** than those adjustments (a dependency on `tauri::*`, the lifecycle log beyond the two records, a non-moving type), stop extracting: take the fallback in `01` section C
   (a GPUI loop over `RecoveryMachine::step` / `next_deadline`), record that in the commit message of a docs-only change to this plan folder, and tell the orchestrator before stage 3.
2. **Failing tests first.** In `crates/keitora-core/src/recovery/driver.rs`, create the module skeleton (traits and types with `todo!()` bodies) and move the driver tests that do not use
   `RecoveryGate`, `ServerGate`/`GateRefusal` or `lifecycle::with_capture` (those stay in Tauri, e.g. `record_timing_goes_to_the_lifecycle_log`). Add one new test: a recording `Recorder`
   receives the machine's `phase(from, to, reason)` and `timing(..)` records during a crash episode. Move `FakeHeadroom` first (step 3) so the tests compile; confirm they fail on the `todo!()`s.
3. `crates/keitora-core/src/headroom.rs`: add `FakeHeadroom` under `#[cfg(any(test, feature = "test-support"))]`; delete it from `src-tauri/src/headroom.rs` (`:14-58`). The Tauri tests keep using
   `crate::headroom::FakeHeadroom` through the existing `pub use keitora_core::headroom::*`.
4. Move into `crates/keitora-core/src/recovery/driver.rs` (add `pub mod driver;` to `recovery/mod.rs` and update its doc comment): `ResumeReport`, `ResumeRunner`, `ResumeDispatch`, `Executor`
   (stays a trait object), `Clock`, `Driver` and its methods, `run_resume`, `GateView` and its `Default`, and the handle: `PayloadReader`, `RecoveryHandle` (all its methods, including
   `start_fresh`'s contract: `false` and nothing sent when the key has no queue entry that is not already `resuming`), `TransferGuard`, `Parked` and `Parked::spawn` (thread name stays
   `herdr-recovery`), `controller(params) -> (RecoveryHandle, Arc<RwLock<GateView>>, Parked)`, and `recording_handle` under `#[cfg(any(test, feature = "test-support"))]`.
5. Add the `Recorder` trait: `fn phase(&self, from: &'static str, to: &'static str, reason: String)` and `fn timing(&self, sustain_ms: u64, resume_ms: u64, sessions: u32, failed: u32, final_cap: u32)`,
   `Send`. `Driver::new` takes a `Box<dyn Recorder>`; `controller` takes one too (or a default no-op recorder through a second constructor, `controller_with(params, recorder)`; choose one and keep Tauri's call
   explicit). The driver passes `from.as_str()` / `to.as_str()` of the machine's `Phase`.
6. Tauri adapts: `tauri/recovery/driver.rs` becomes a thin re-export or is deleted; `tauri/recovery/mod.rs` keeps `RecoveryGate`, `ServerGate`, `GateRefusal`, `Notifier`, `NoopNotifier` (and the
   `tauri::AppHandle` impl) and `BackendResumeRunner`, wraps the core view with `RecoveryGate::from_view(view)` at the place `controller` was called (`tauri/recovery/mod.rs:323`), and re-exports
   `recording_handle` so Tauri tests compile. Implement `Recorder` in `src-tauri/src/lifecycle.rs` over `lifecycle::record(LifecycleEvent::RecoveryPhase { .. })` and `RecoveryTiming { .. }`.
7. Run the validation. Pre-existing Tauri tests change only in imports.

## Validation

Run the environment preamble from `000-prompt.md`, then:

```bash
cargo test -j 4 -p keitora-core
cargo test -j 4 -p keitora
cargo clippy -j 4 --workspace --all-targets -- -D warnings
pwsh scripts/cross-check.ps1 -Target linux -Clippy
```

## Commit message

The body records the dry read (fill in what was actually found):

```
refactor(core): move the recovery driver and handle into keitora-core

Move Driver, Executor, ResumeRunner, GateView, RecoveryHandle, Parked and
controller from the Tauri backend into keitora_core::recovery::driver, add
a Recorder trait for the two lifecycle records, and move FakeHeadroom to
the core test-support feature. Tauri keeps its gate, notifier and runner
and implements Recorder over the lifecycle log.

Dry read: <what the read of recovery/driver.rs and recovery/mod.rs found;
only the planned adjustments were needed>.

Co-Authored-By: Claude Opus 5.5 <noreply@anthropic.com>
```

## Risks / notes

- This touches the shipping app's crash recovery: do not reorder or rename machine inputs; keep the `herdr-recovery` thread name.
- `controller` now returns the shared view; make sure `RecoveryGate::from_view` reads the same `Arc<RwLock<GateView>>` the driver publishes (the driver publishes before any command of a step runs).
- The recorder is `Send` and boxed; make sure no test relies on the lifecycle capture inside core tests.
