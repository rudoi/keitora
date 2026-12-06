# 0240 — Implementation entry point

Proposal (binding design, read it first, in full): `plans/0240-concurrent-resume.md`. It is
singletonized: types, signatures, file:line anchors, the §3.6 thread tables, the §7 shared-state
walk and the Tests list are all decided there. Stage files point at its sections and do not
restate them. Line numbers in the proposal were checked against `50c48496` and drift; the symbol
names are the anchor.
Branch: `llm/<user>/keitora/0240-concurrent-resume`.

## Stages (sequential: each builds, tests and commits before the next starts)

Implementation is strictly sequential. No stage starts before the previous one is committed
with its crates' tests and clippy green.

| # | File | What | Crates |
|---|---|---|---|
| 001 | `001-probe-counters.md` | keyed stamps + sink, `with_shared_recorder`, `RecoveryFinalCap` gauge + `Snapshot::gauge`, `HerdrSpawn` counted in `Server::call_labeled`, harness re-exports | `keitora-probe-counters`, `keitora-live`, `keitora-app` |
| 002 | `002-intent-epoch.md` | `FlagStore` intent epoch: `read_lane`, `update_with` / `Intent`, `bump_all`, `update_checked`, `Epoch`, `Why`, `Checked` | `keitora-live` |
| 003 | `003-claim-and-launch-path.md` | `SessionMap` claim guard; `launch_target` / `launch_steps` / `resume_current` / `moved_choose` adopt it: claim first, reads after, checked first write, step-boundary checks, abort path, checked commit, lost-claim wait | `keitora-live` |
| 004 | `004-actors-bump-and-write-first.md` | terminate, stop_all, release, release_project, check_quit, shutdown bump inside their own flag write and write before they close | `keitora-live` |
| 005 | `005-hook-file-lock.md` | one process-wide lock around the global Antigravity file read-merge-writes | `keitora-core` |
| 006 | `006-pane-poller.md` | `PanePoller` / `Waiter`, `Sessions.generation` as `Arc<AtomicU64>`, `pane_io` switch, fake host per-lane controls, list-count tests moved | `keitora-live` |
| 007 | `007-core-recovery.md` | `ResumeThreads` + bounded drain, `Event::UserTook`, `GateView::queued`, `build_queue` stable sort, final-cap gauge in `RecordTiming`; a fallback is not load | `keitora-core`, `keitora-live` (compile fixes, fallback) |
| 008 | `008-concurrency-wiring.md` | turns concurrency on: threaded dispatch, `GpuiRunner` direct call, generation bumps, shutdown wait, `admit_user` / `admit_session`, `UserTook` sends, active-project order, keyed resume stamps, doc rewrites | `keitora-live` |
| 009 | `009-concurrency-default.md` | `resume_concurrency` default 3 → 6, test pins, build-plan note | `keitora-tasks`, `keitora-core` (tests), docs |
| 010 | `010-harness-and-perf.md` | keyed sink in the harness, `resume_numbers` pairing / `paired` / `max_overlap`, `resume_json`, probe changes, suite check, `herdr_spawns_per_s`, `final_cap` | `keitora-harness`, `keitora-perf` |
| 011 | `011-app-recovery-pane-test.md` | a pane launched during `Resuming` is not `Recovering` once `UserTook` settles it | `keitora-app` |

## Why this order is safe

The rule: **no commit may leave a window where concurrency is live but its protections are
not.** Concurrency becomes live in exactly one place, stage 008 (`ResumeDispatch::Threads`, the
`GpuiRunner` direct call, and `admit_user` admitting `Resuming`). Everything a concurrent
resume or a mid-resume user launch relies on is committed before it:

- 001 and 002 add inert building blocks (counters, the epoch API). Nothing calls them in a
  behaviour-changing way.
- 003 adds the claim guard and the checked commit while resumes still run one at a time on the
  session worker. Behaviour is unchanged apart from the new protections. 004 makes every actor
  bump and write first. Between 003 and 004 no bump is ever issued, so the checks never fire;
  that is correct, not a gap, because nothing is concurrent yet.
- 005 (hook-file lock) and 006 (shared poller) remove the shared-state hazards of the §7 walk
  and the herdr call growth before any thread overlap exists.
- 007 adds the core pieces (`ResumeThreads` drain, `UserTook`, `GateView::queued`, order,
  gauge) unused by production. `UserTook` is never sent and `queued` is never read until 008.
- 008 flips the switch together with the generation bumps (`recovery_start`, `server_gone`,
  `Exec::drop`), the shutdown wait, `admit_session`, and the `UserTook` sends, which must land
  in the same commit: admitting launches without `UserTook` leaves their panes stuck behind
  "recovering", and threaded dispatch without the bumps lets a straggler touch a new server.
- 009 raises the default to 6 only after 008, so a default of 6 never runs under inline
  dispatch's old guarantees. 010 and 011 measure and pin; they change no behaviour.

Deviations from the suggested ordering, and why:

- The proposal's generation bumps at `recovery_start` and `server_gone` are listed in 008, not
  earlier. Bumping earlier would be harmless, but they only matter once resumes can outlive a
  run, so they stay with the switch they protect.
- The §3 first-write check, abort path and step-boundary checks (stage 003) need the `still`
  argument on `wait_seen` / `watch_window` and `Seen::Stopped` / `Watch`. Those are part of 003,
  not 006, so the poller later keeps the same signatures.
- Stage 003 tests hold a lane with the existing global fake-host controls (one held lane at a
  time). 006 migrates them to per-lane controls together with the poller.
- Stage 003 and 004 are the split of the proposal's largest step; each commits green.

## Test rigor

- Every behaviour in the proposal's Tests section is owned by exactly one stage (each stage file
  lists them). Where the proposal says "held at create, at seen, mid-watch, and just before the
  commit", all four hold points are tested, not a sample.
- Race tests are deterministic: they use the fake host's hold / exit controls and channels, not
  sleeps. A test that passes by timing alone is not done.
- A test that pins old behaviour (`while_recovery_resumes_restarts_and_launches_are_refused`,
  `a_user_launch_is_admitted_only_while_healthy`, the default-3 asserts) is rewritten in the
  stage that changes that behaviour, never deleted.
- Concurrency tests use `with_shared_recorder` (stage 001) so overlap is observed across threads.
- Tests that assert exact `"list"` call logs are fixed in 006 (drop `"list"` entries before
  comparing), the stage that changes how many lists occur.

## Measurement

Measurement is part of the Testing stage, not a commit stage: `scale-home-resume` runs at caps
4, 6 and 8, the 10-run baseline seed on an isolated scale home, removing `.never_baselined()`,
and re-baselining the session-start and live-scale info metrics that `call_labeled` counting
shifts. Stage 010 ships the harness and suite changes that make those runs possible; it does not
run them and does not seed the baseline.

## Rules for every stage

- Tests ship in the same commit as the logic (`#[cfg(test)]`). Untested new logic is not done.
- Run the touched crates' tests: `cargo test -p <crate>`. Run `cargo clippy -p <crate>
  --all-targets -- -D warnings` before committing. The full workspace suite runs in Testing.
- Environment for every cargo run: `TMP`/`TEMP` = `D:/scratch/0240-tmp`. Unset every `HERDR_*`
  variable (the shell sits in a live herdr pane). Never start, stop or talk to a real herdr; the
  `sessions` tests use the fake host.
- No task numbers, stage names or plan paths in code or commit messages (`AGENTS.md`). Use
  placeholder names only (`proj`, `alpha`, `wt`).
- Commit messages are plain Conventional Commits and end with
  `Co-Authored-By: Claude Opus 5.5 <noreply@anthropic.com>`. The pre-commit hook runs cargo
  check, so let it finish.
- Never kill keitora or herdr processes by image name.
