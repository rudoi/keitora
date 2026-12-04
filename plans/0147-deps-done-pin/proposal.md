# 0147: a finished install shows `Done` before its pin

The keitora-core test
`deps::service_host_tests::a_fake_install_with_no_server_ends_done_and_pins_it` fails now and
then: the run is `Done`, but `pinned_bin` is unset. #144 hit it.

## Facts (`crates/keitora-core/src/deps`)

- **The install thread** (`Inner::run`, `upgrade.rs`) drives the run to an outcome, then calls
  `Inner::finish`. On success the run has already written the pin through `HerdrConfig::set_pinned`
  (`upgrade.rs`).
- **`finish`** (`service.rs`) does three things in order:
  1. Under the state lock, it marks the track terminal, sets `st.run = RunState::Done { .. }`, and
     emits the terminal `deps://progress` event (`emit_after`, which releases the state lock first).
  2. `refresh_machine()` re-reads the pin, the current exe, its `--version`, the route and the
     overwrite target, and stores them in `st.machine`.
  3. `publish()` builds the snapshot and emits `deps://status`.
- **`snapshot()`** builds `pinned_bin` from `st.machine.pinned`. Between steps 1 and 2 the run reads
  `Done`, while `machine` still holds what the run read at its start (no pin on a fresh install).
- **The test** polls `snapshot()` every 20 ms until the run is no longer `Running`, then asserts the
  pin is set. When its poll lands in that gap, it fails.
- **The same gap in the product:** the GPUI settings page and the Tauri command layer both read
  `snapshot()`. A read in the gap shows "done" with the old pin, or with none. The
  `deps://status` event that follows is correct.
- **A second, related race:** `set_herdr_bin` is refused only while the run is `Running`. Once
  step 1 makes the run `Done`, a user pin can be written and its `refresh_machine` stored before
  `finish`'s own step 2 runs. Step 2 can then store a machine it read before the user's write. So
  the stale pin is not only visible for a moment; it can stick until the next refresh.

## Root cause

`finish` makes the terminal run state visible before the machine state it depends on is
current.

## Proposal

1. **Split the read from the store.**
   - `Inner::read_machine(&self) -> Machine` does today's reads, without the lock.
   - `refresh_machine()` becomes `self.lock().machine = self.read_machine()`. Every existing caller
     keeps its behaviour.
2. **In `finish`:** read the machine *before* taking the lock. Then, in the same locked section that
   sets the terminal `run`, also set `st.machine`. Drop the separate `refresh_machine()` call after
   it. `publish()` still follows, so the event order stays the same: terminal progress, then status.
   - The run is still `Running` while the machine is read, so `set_herdr_bin` can't write a pin in
     between. Any pin written after `Done` is stored by `set_herdr_bin`'s own refresh, after
     `finish`'s store, so the second race closes too.
   - A `finish` that turns out stale or redundant (the track filter returns early) has paid for one
     `--version` probe. That is rare (a spawn failure racing a run) and harmless.
3. **Deterministic regression test,** at the service's public seam, with a gate in the gap:
   - The test's event sink forwards to the `Recorder`. When the terminal `deps://progress` event
     arrives (stage `done`), it calls `snapshot()` on the service and records `run` and
     `pinned_bin`.
   - The sink holds a `Weak<DepsService>`, set once the service is built, so there is no cycle.
   - Today that event is emitted exactly in the gap: after `run` is `Done`, before the machine
     refresh. So the probe reads `Done` with no pin, every run, on every OS: red. With the fix,
     `Done` and the pin are stored together: green.
   - This is safe from deadlock: `emit_after` releases the state lock before emitting, and
     `snapshot()` takes only the state lock. (Holding the emit lock means a re-entrant emit would
     deadlock, but `snapshot()` emits nothing.)
   - Name: `a_finished_install_is_never_seen_done_without_its_pin`.
4. The existing polling test stays as it is; with the fix it cannot fail this way.

## Not changed

- Event order and payloads.
- The Tauri and GPUI hosts.
- The other `refresh_machine` callers (`set_herdr_bin`, `restart_to_finish`, `refresh`, `recheck`,
  the deferred restart, the doctor). They already refresh before they publish, and their states
  aren't terminal run states that a poll waits on.

## Validation

Validation is the standard lane set, run with `KEITORA_CONFIG_HOME` and the home override at a temp
dir, and with `HERDR_*` stripped:

- `cargo fmt --check`.
- Clippy ×3 with `-D warnings`.
- `cargo test --workspace -j 4`, plus `yarn test` and actionlint.
- Every commit builds.

Red first: the new test alone fails against today's `finish`, and that failure is recorded.

## Commits (keitora repo, with the usual trailer)

1. `fix(deps): store the machine with a finished run's state`: the test and the fix together, so
   every commit is green.
2. Plan docs.

## Refine verdict: approve with binding revisions

A read-only adversarial review confirmed the root cause, found no other way to get a Done
without a pin, and checked the deadlock and determinism claims. These revisions are binding.

- **R1. Narrow the second-race claim.** The fix closes the stale store only against
  `set_herdr_bin`, which is refused while a run is going.
  - `recheck()`, `refresh()` and the doctor's `herdr_row` are not refused. The GPUI settings
    worker and the Tauri layer call them, and any of them can still read before the run writes
    the pin, then store after `finish`. The last writer wins.
  - That race is older than this change and isn't the flake. It is listed under "Not changed",
    and a ticketed store, where a read stores only if no later-started read has stored, is
    filed as #150.
- **R2. The test proves its probe ran.** The sink records each probe. The test asserts there was
  exactly one probe, on stage `"done"` (`Stage` is snake_case), then asserts its `run` is `Done`
  and its `pinned_bin` is set.
  - The test builds its own `Arc<DepsService>`, and the sink holds a `Weak` to it.
  - It calls `wait_idle` before the tempdir drops.
- **R3. A stale `finish` stores nothing.** The machine is read before the lock and stored inside
  the same locked section as `st.run`, after the stale-run early return. A stale call throws its
  read away.
- **Note, taken:** Failed runs now also store their machine together with the Failed state, for
  example after a restore. This is consistent, and noted here.
- **Note, taken:** the existing polling test also checks that `pinned_bin` matches the last
  status event.

## As built

The approach changed after code review. Commit: `fix(deps): read the new pin before a finished
install shows done`.

- **What review found.** The planned fix read the machine at the top of `finish`, before the
  terminal state was stored. That read includes the new binary's `--version`, which can be slow
  on Windows on its first run. It widened a pre-existing gap:
  - an upgrade's deferred restart can complete while the run still reads `Running`;
  - it then never clears `restart_pending`;
  - or, if it fails instead, the failure is not carried into the run.
  Review also flagged a nit: a stale `finish` ran a probe it then threw away.
- **What was built instead.**
  - `swap` (`upgrade.rs`) calls `refresh_machine()` right after `set_pinned` succeeds, while the
    run is still `Running`, before the restart is made or deferred.
  - `finish` is unchanged: it stores the terminal state, then refreshes and publishes as before.
  - A `Done` only comes from `swap`, so the run is never seen done without its pin.
  - The deferred-restart gap is as narrow as before.
  - The stale-`finish` nit no longer applies.
- **What no longer holds from the plan.** The claim that the fix also closes the stale-pin race
  against `set_herdr_bin` no longer holds. All of the last-writer-wins machine races now belong
  to #150, which tickets the reads.
- **Test.**
  - `a_finished_install_is_never_seen_done_without_its_pin` probes `snapshot()` from the sink at
    the terminal `done` progress event, through a `Weak` to the service, and asserts the probe ran
    exactly once.
  - It was red before any fix ("done, but the pin isn't in the snapshot yet") and is green now.
  - The existing polling test also checks that the pin matches the last status event.
  - The shared `parts()` builder serves both rigs.
- **Quality.** The `/code-review high` findings are handled as follows:
  - The important one is fixed by the approach change above.
  - The last-writer-wins race is pre-existing and belongs to #150.
  - The nit is moot.
  - The simplify pass was done inline, given the 3-line production diff.
