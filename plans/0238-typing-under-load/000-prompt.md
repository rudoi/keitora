# Implementation entry point

Proposal (binding, singletonized): `plans/0238-typing-under-load.md`. The loss check is
`plans/0238-typing-under-load/loss-report.md`. Read both and `AGENTS.md` before starting. Stage
files below name the proposal sections and decisions they implement; they do not paste the
document, so keep it open. Where a stage file and the proposal disagree, the proposal wins and the
disagreement is reported, not silently resolved.

Branch: `llm/andrew/keitora/0238-typing-under-load` (already checked out; never switch branches).
Fork work (stage 006) happens on a **new branch in `D:/repos/keitora-herdr`**, never on its main.

## Stages

1. `001-sched-crate.md` - `crates/keitora-sched`: pure API, parsing, planners, fake-`Os` tests, per-OS backends, thread smoke test; workspace member; `docs/architecture.md` crate map.
2. `002-isolated-guard-and-sidecar-bin.md` - the two-optional-live-servers guard, `check_server_vars` allows `KEITORA_SCHED`, `fork_server_vars_with`, `drive.rs`/test call sites, and the poc fork-bin default replaced by the pinned sidecar path.
3. `003-attribution-instrumentation.md` - zones, lock-wait histograms, loaded-suite info metrics, injector boost (`boost_injector`), fork-trace copy and its scrubber.
4. `004-knobs-and-mitigations-flag.md` - `Knobs.scheduling`, `--mitigations` end to end (`keitora-perf` to harness to app settings), `typing_env` fields, `with_mitigations`, `compare`/`compare-each` expansion.
5. `005-app-wiring.md` - policy resolution and `set_policy` in boot before `shell::home::start`, UI/process boost, stream thread boosts, boot log, state-file key, the Performance drawer section.
6. `006-server-side.md` - `KEITORA_SCHED` through `server_command` in `keitora-live`; fork `src/sched.rs`, `init_server` hook, tokio `on_thread_start`, contract test (fork repo, own branch, own commit); pin bump; local sidecar build.
7. `007-measurement.md` - HUMAN-GATED. Attribution and off/on/compare-each runs, `attribution.md`, decision rules applied, default set and UI level updated in code if the rules say so.

## Sequencing

Strictly sequential for stages 001 to 006: finish and validate a stage, commit it, then start the
next. Never start a stage while the previous one fails validation. Why this order:

- 001 first: every later stage depends on `keitora-sched` (names, `Policy`, `boost_injector`,
  `server_env`).
- 002 before 003: 003's fork-trace copy and the isolated runs need the working guard; the guard
  touches only harness/live/probe, not sched behaviour. 002 and 001 are independent of each other
  except that 002 allows the `KEITORA_SCHED` var name and calls `keitora_sched::server_env()`
  (returns `None` until a policy is set, so 002 is inert until 005).
- 003 needs 001 (injector boost) and 002 (the `KEITORA_PERF_TRACE` var plumbing and sidecar
  default).
- 004 needs `Knobs.scheduling` (defined here, not in 005, because the harness flag feeds it), 001
  and 003's report shape. After 004 the flag parses and is recorded, but nothing applies a policy
  until 005.
- 005 is the first stage where a policy actually takes effect in the app. 006 then makes the server
  honour it.
- 002 and 001 could run in parallel (disjoint files) if two implementers are available; the rest
  may not. Default: sequential.
- 007 is last and cannot be automated: it needs a person to state `--confirm-quiet` on a quiet
  Windows machine with release builds and a built pinned sidecar. An implementer agent stops at
  the end of 006 and reports; the measurement stage is driven by a person.

## Test rigor

- Every stage with new Rust logic ships `#[cfg(test)]` tests in the **same commit** as the logic
  (AGENTS.md). Each stage file names the tests it owns; they are the minimum.
- Per stage: `cargo test -p <touched crates>` and
  `cargo clippy -p <touched crates> --all-targets -- -D warnings` must pass before the commit. Run
  clippy again after any rebase. Feature-gated code (harness `perf`) is tested the way CI does it
  (see `plans/0237-perf-baseline-at-scale/000-prompt.md`, Test rigor).
- Stages that change a type shared across crates (002, 005) also run `cargo build --workspace`.
- Full `cargo test --workspace` once at the end of stage 006, and `yarn test` once there (no
  TypeScript is expected to change). The fork's own full suite runs in stage 006.
- Before committing: `git grep -nE '#[0-9]{3,4}' -- <changed files>` and
  `git log -1 --format=%B | grep -E '#[0-9]'` must both be empty.

## Environment rules (every cargo/test/build run)

- Set `TMP` and `TEMP` to `D:/scratch/0238-tmp` (create it) for every cargo and test run. Never
  bulk-delete `%TEMP%`; empty your scratch dir by exact path only. Keep at least 150 GB free on
  D:; delete your own `target/debug/incremental` before building if under.
- Strip every `HERDR_*` env var (and any scratch `XDG_*`) before any build or test that might
  touch herdr or the fork. Shells run inside a live herdr pane, so these are inherited.
- Never kill processes by image name: a real Keitora runs alongside. Kill only by exact PID of a
  process you started.
- Never touch the live herdr, the managed `keitora-herdr` server, or the real Keitora home
  (`%APPDATA%\keitora`, `%LOCALAPPDATA%\keitora`, `.keitora`, `.herdr`). Tests mock or isolate. Do
  not run `dev:isolated`, `perf --live`, or the gated herdr tests in this environment; they are
  stage 007 and are human-run.
- Never copy system binaries (`cmd.exe` etc.) or run CLI-named fakes in tests.
- Do not run heavy runs under load; a running game is not "busy", but UBT/cl.exe or low RAM are.

## Commit rules

- Plain Conventional Commits, `type(scope): description`. No task or plan identifiers anywhere:
  not `#238`, not "Stage N", not `plans/...` paths, in code, comments, or commit messages.
- Placeholder names only in fixtures and examples (AGENTS.md table).
- Keitora-repo commits end with the trailer
  `Co-Authored-By: Claude Opus 5.5 <noreply@anthropic.com>`.
- Commits in the **keitora-herdr fork repo** (`D:/repos/keitora-herdr`) carry **no AI co-author
  trailer** (the fork's AGENTS.md): lowercase conventional subject, no emojis.
- A pre-commit hook runs `cargo check`; edit and stage, then commit. Never push; the person pushes
  the fork commit and the branch.
- Keep `WORKFLOW_STATE.json` current at every stage transition and commit.

## What stops the line

Stop and report (do not improvise) if: a stage needs something the environment rules forbid; a
proposal statement is contradicted by the source in a way that changes a Decision; the fork commit
is not yet pushed when 006 needs to bump the pin (see that stage); a validation fails twice for the
same reason.
