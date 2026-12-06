# Implementation entry point

Proposal (final, do not change its decisions): `plans/0242-rail-before-activity.md`. Read it and
`AGENTS.md` before starting. Stage files below name the proposal sections they implement; they do
not paste it, so keep it open. Where a stage file and the proposal disagree, the proposal wins and
the disagreement is reported, not silently resolved.

Branch: `llm/andrew/keitora/0242-rail-before-activity` (already checked out; never switch branches).

## Stages

1. `001-core-workflow-split.md` - `keitora-core` `workflow.rs`: slot fields, `DiscoveryJob`/`Install`, `queue_discovery`, walk-free `read_workflow` with the root fast path, `install_discovery`, new exclusions, blocking test helper. The engine keeps today's behaviour through a temporary inline walk.
2. `002-core-discovery-thread.md` - `keitora-core` `activity/mod.rs`: `Arc<Mutex<Inner>>`, discovery thread, `InFlight`, `Drop`, `set_on_change`, `drain_discovery`, job collection in `compute_unstamped`, `discovery_first_pass_done` stamp. Removes the temporary inline walk.
3. `003-event-and-backend-hook.md` - `Event::ActivityChanged` with its `route_event` arm, `on_change` install in the real backend, `quiesce` drain, backend tests.
4. `004-app-first-batch.md` - demo-backend activity read knobs, `first_batch_reads`, `RailView::new` split, spawned activity follow-up, `activity_settled`/`when_settled`, rail and store tests.
5. `005-harness-and-perf-suites.md` - `when_settled` in screenshot and `scale_perf`, derived `first_frame_after_live_open_ms`, 28-phase list, per-view metrics and budgets, suite tests, baseline-note plumbing; full workspace validation.
6. `006-baseline-refresh.md` - HUMAN-GATED. Re-baseline the two scale-home startup suites on a test home and check the acceptance targets.

## Sequencing

Strictly sequential: finish, validate and commit a stage before starting the next. Every stage
leaves the whole workspace compiling and its tests green (an `Event` variant lands together with
its `route_event` arm; the engine keeps working at every step). Why this order:

- 001 and 002 are split so the pure slot logic is tested before threads exist. Because
  `read_workflow` stops walking in 001, the engine temporarily does queue + walk + install inline
  under the lock, which preserves today's behaviour; 002 replaces that with the thread.
- 003 needs 002 (`set_on_change`, `drain_discovery`).
- 004 needs 003 (`Event::ActivityChanged`) for the event-routing tests and uses the demo knobs it
  adds itself.
- 005 needs 004 (`when_settled`, phase stamps).
- 006 cannot be automated: it needs a quiet machine, release builds and a person.

An implementer agent stops after 005 (with full validation) and reports; 006 is driven by a person.

## Test rigor

- Every stage with new logic ships `#[cfg(test)]` tests in the **same commit** (AGENTS.md). Each
  stage file names the tests it owns; they are the minimum.
- Per stage: `cargo test -p <touched crates>` and
  `cargo clippy -p <touched crates> --all-targets -- -D warnings` must pass before the commit. Re-run
  clippy after any rebase. Feature-gated code (harness `perf`/`screenshot`) is checked with the same
  feature flags CI uses.
- Stages that change a type shared across crates (003, 004) also run `cargo build --workspace`.
- Full `cargo test --workspace` at the end of stage 005, plus `yarn test` once (no TypeScript is
  expected to change).
- Before committing: `git grep -nE '#[0-9]{3,4}' -- <changed files>` and
  `git log -1 --format=%B | grep -E '#[0-9]'` must both be empty.

## Environment rules (every cargo/test/build run)

- `mkdir -p D:/scratch/wt-tmp` and set `TMP` and `TEMP` to `D:/scratch/wt-tmp` for every
  cargo run. Never bulk-delete `%TEMP%`; empty your scratch dir by exact path only.
- Strip every `HERDR_*` env var (and any scratch `XDG_*`) before `cargo test` or any build that
  might touch herdr. The shell sits inside a live herdr pane, so these are inherited; tests must
  never touch the running herdr.
- Never run perf suites, `dev:isolated`, or the app against the live home (`%APPDATA%\keitora`,
  `%LOCALAPPDATA%\keitora`, `.keitora`, `.herdr`). Smoke only on a Test home
  (`pwsh scripts/test-home.ps1`), and only in stage 006 by a person.
- Never kill processes by image name; a real Keitora runs alongside. Kill only by exact PID of a
  process you started. Never copy system binaries in tests.

## Commit rules

- The pre-commit hook runs `cargo check`: edit and stage, run the tests, then commit once they pass.
- Plain Conventional Commits, `type(scope): description`. No task or plan identifiers anywhere: not
  `#242`, not "Stage N", not `plans/...` paths, in code, comments or commit messages.
- Code comments explain what/why on their own terms and never mention task numbers or plan paths.
- Placeholder names only in fixtures, examples and test data (AGENTS.md table).
- Every commit ends with the trailer `Co-Authored-By: Claude Opus 5.5 <noreply@anthropic.com>`.
- Never push. Keep `WORKFLOW_STATE.json` current at every stage transition and commit.

## What stops the line

Stop and report (do not improvise) if: a proposal statement is contradicted by the source in a way
that changes a decision; a stage needs something the environment rules forbid; a validation fails
twice for the same reason.
