# 0136 — The rest of the quiet backend, and the perf-overlay stall

Branch `llm/andrew/keitora/0136-quiesce-threads-perf-stall`, off gpui-poc `3b500da5`.
Task #136, follow-ups from the flaky-test hunt (#130).

## 1. Deps install and restart threads

`RealBackend::quiesce` (test builds) drained the backend, settings and session workers, but
not the dependency service's own threads:
- `deps-install`, started by `start_install`;
- `deps-restart`, started by a restart deferred until recovery settles.

Both read and write the pin and the registry, so a test that returned with one still
running would delete its sandbox under it.

**Fix.**
- Every install and deferred-restart thread starts through one helper, `spawn_run`.
  - It counts the thread in flight under a guard.
  - The guard leaves the count as the thread ends, notes a panic, and wakes waiters.
- `wait_idle(limit)` waits on a condvar, bounded, until nothing is in flight. It reports
  true only if no run ever panicked. Bounded, so a run stuck on a fake can't hang a test's
  teardown.
- `Settings::quiesce` calls it after draining the settings worker, with a 30 s limit.
- Production behaviour is unchanged: nothing calls `wait_idle` outside teardown, and no
  handle outlives its run (an early version kept handles; review replaced them with the
  count).
- On a timeout, teardown panics, which fails the test. A line on stderr would pass
  unnoticed while the sandbox is deleted under the live run.

**Test.** `waiting_for_idle_returns_once_the_install_thread_ends`:
- With nothing started, the service is idle at once.
- After a fake install starts, `wait_idle` returns true and the run no longer reads
  `Running`.
- It fails against a stub `wait_idle` that returns at once.
- `waiting_for_idle_gives_up_at_its_limit_on_a_run_still_going` holds an install on a
  network that waits to be released. A short limit then reports false, and after the
  release the wait reports true.

## 2. The perf-overlay stall

`the_perf_overlay_samples_while_subscribed_and_stops_with_the_backend` sometimes found no
sample within its 30 s deadline under heavy load (5 of 43 runs in one loop, 1 of 5 in
another, at 79–99% CPU).

**Most likely root cause: the lease, not the machine.**
- The sampler (`keitora-core/src/perf/sampler.rs`) primes with a full process refresh,
  waits `FIRST_TICK_DELAY` (1 s), and then at the top of its first tick checks the
  subscription lease. It refreshes again, infers, and only then publishes the first
  snapshot.
- The lease is `LEASE` (10 s) from the last subscribe. The app renews it every
  `LEASE_RENEW` (4 s, `gpui/app/src/perf_lease.rs`). React renews every 4 s too
  (`LEASE_RENEW_MS`, `src/lib/usePerfSnapshot.ts`).
- The test subscribed once and never renewed. When the priming refresh took more than
  about 9 s under load, the first tick found the lease lapsed, and the sampler stopped
  without publishing. The test then waited out its whole 30 s.

**Fix.** The test renews every 4 s while it waits, as the app does. The deadline stays at
30 s, and the stale "within 10 s" message now says 30 s.

- The prime time behind the lapse wasn't measured. A sampler panic would look the same:
  no sample, and the running flag cleared. So the assertion message now reports whether
  the sampler is running and whether the lease is active. A future failure then tells a
  lapse apart from a dead sampler.

**A production cousin, fixed too.**
- The backend stamped the lease when its worker reached the subscribe job, not when the
  app asked.
- The app's next renewal is timed from the previous one finishing. So a worker busy for
  more than about 6 s let a running sampler's lease lapse, and the overlay went blank
  until a fresh sampler had primed.
- `perf_subscribe` now renews the lease at once and queues the rest.
  `a_perf_subscribe_renews_the_lease_before_its_job_runs` holds the worker and checks
  that the lease is already active. It fails without the change.

**Not changed.**
- The sampler itself.
- A bounded or cheaper first sample, because the app never hits this.
- Two full process refreshes before the first sample are the sampler's design (CPU% needs a
  delta). On a loaded machine they can take seconds, which only matters to a subscriber
  that doesn't renew.

## Refine: review outcomes

- **Fact-check:** every causal claim holds. Corrected: React's renewal lives in
  `usePerfSnapshot.ts`, and the handle list grew without bound in production (now pruned
  on each push).
- **Adversarial: sound with changes, all taken.** The changes are the teardown panic on a
  timeout, the diagnostic assertion and the softened "most likely", the immediate lease
  renewal in `perf_subscribe`, pruning on each push, and a test of the timeout path.
- **Confirmed safe:**
  - A renewal always restarts a stopped sampler: the running flag's compare-exchange and
    the sampler's second lease check leave no gap.
  - The threads mutex is a leaf lock.
  - A deferred restart started from an install is pushed before the install ends.

## Validation

- fmt, three clippy runs, workspace tests and the `--bins --features` run, `yarn test`, and
  every commit building.
- **Stress:** the backend-real lib binary repeatedly under the current load, with the perf
  test watched.

## Commits

1. `plan(gpui-backend-real): drain the deps threads and fix the perf overlay's stall`.
2. `fix(core): wait for the dependency service's threads; quiet them in test teardown`.
3. `test(gpui-backend-real): renew the perf lease while waiting for a first sample`.

## Quality pass

- **`/code-review high`**, all taken but one:
  - The teardown wait doesn't fail a test that is already unwinding, since a second panic
    aborts the binary.
  - It runs on every quiesce, not only the first.
  - A panicked run reads as not idle.
  - The limits in failure messages come from their values.
  - Skipped: keeping the sandbox alive after a timeout, since the test has already failed.
- **`/simplify`:**
  - The handle list and polling were replaced by the in-flight count and condvar, with one
    spawn helper for every run thread.
  - Skipped:
    - sharing the 4 s renewal constant with the app crate, which backend-real can't import;
    - a generation counter to skip repeated quiesces (a few ms per teardown);
    - one registry for every kind of thread (beyond this task).

## Results

- **Backend-real lib under load, before the review changes:** 4 of 4 runs clean (the loop
  was stopped early to rebuild).
- **One src-tauri timeout, then not reproduced.** One full workspace run had
  `deps::service_tests::a_deferred_restart_that_never_settles_fails_the_run` time out
  ("the run to fail" within 20 s).
  - That binary took 27.7 s in that run, against its usual ~8 s, so the machine was
    heavily loaded.
  - An A/B of the base and fixed src-tauri lib binaries, alternating under the same load,
    passed 15 of 15 runs on each side. The test alone passed 5 of 5.
  - The run count's lock is a leaf: never held while taking another, and released by the
    condvar wait. So there is no deadlock path.
  - The next full workspace run was green.
- **Final validation** on gpui-poc `8f384be9`:
  - every commit builds;
  - fmt and three clippy runs are clean;
  - workspace tests, the `--bins --features` run and `yarn test` (1480) pass;
  - the live registry is untouched.
