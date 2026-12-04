# Implementation entry point

Proposal (source of truth for the original wording): `plans/0237-perf-baseline-at-scale.md`.
The refined plan is split by concern: `plans/0237-perf-baseline-at-scale/00-index.md` (read it
first; it lists the documents, the dependency order and the global decisions), then `01` to `07`
and `loss-report.md` in the same folder. Read those and `AGENTS.md` before starting. Stage files
below say which plan sections they implement; they deliberately do not paste the documents.

Branch: `llm/andrew/keitora/0237-perf-baseline-at-scale` (already checked out; never switch
branches).

## Stages (strictly in this order)

1. `001-platform-and-scripts.md` - `perf.ps1` and `test-home.ps1` per-OS binary resolution and no `-j`, `cross-check.ps1 -Features`, the harness-perf CI type-check step, README Platforms section, `ci-local.ps1` drift table.
2. `002-ab-driver.md` - `scripts/perf-ab.ps1` (old-vs-new A/B driver); built and unit-checked, not run for real.
3. `003-probe-counters-crate.md` - `crates/keitora-probe-counters` (counters, histograms, `stamps`, `enabled`/`tracy` features, `zone!` stubs), and `ProcessProbe` with its three OS backends.
4. `004-instrumentation.md` - increment sites, histograms and stamps across `keitora-tasks`/`core`/`live`/`app`, the report `counters` and `process` objects, `memory_source`, `memory_mib`, `Lookup`/`os_optional`.
5. `005-tracy.md` - `tracy` feature wiring, keystroke-path zones, `init_tracing`, "Profiling companions" README section, CI check step.
6. `006-scale-scenario.md` - `SCALE_WORKTREE_COUNTS`, `generated(counts, board)`, `scale`/`scale-2x`, `shape()`, no hard-coded 12 in `keitora-perf`.
7. `007-new-mock-suites.md` - switch, typing-scale/dense/stream/hover, rail-scroll, resize, soak, `spread_pct`, `opt_in`, suite rows.
8. `008-scale-test-home.md` - the `scale` world in `keitora-test-home`, wide trees, workflow mix, task stores, free-space check, `churn`.
9. `009-perf-on-a-home.md` - perf on a home, `perf session-start`, `perf resume`, `--live scale-home`, guards, `perf.ps1` bracket, `live-snapshot.ps1` regex.
10. `010-load-track.md` - `tools/keitora-loadgen`, fake-agent redraw mode, `--load` family, `report_only` class and budgets, the three loaded suites, hitch counts, CI step.
11. `011-results-scaffold.md` - `results.md` template, artifact build notes, follow-up task list draft.

Why this order (and the two places it differs from a naive reading of the index):

- 001 and 002 touch only scripts and docs, so they go first and nothing later can invalidate them.
  002 builds the "new" side from a scratch worktree of `git merge-base HEAD main`, so the A/B can
  run at any time, even after the code stages, and still measures main without this task's code.
- 003 before 004 before everything else in Rust: the registry crate must exist before call sites,
  and the counters, `memory_mib`, `Lookup` and `os_optional` must exist before 007, 009 and 010
  can name them in suite rows.
- 005 (Tracy) only needs 003; it is placed before the suites so the zone names and the CI step
  exist before the suites are written, and because it is small and isolated.
- 006 defines `SCALE_WORKTREE_COUNTS` (the plan lists it under the scale-home document, 03) in
  `keitora-surfaces` because the mock `scale` scenario is the first reader. 008 then reads the
  same constant; neither defines it twice.
- Workspace `members` additions and CI steps move into the stage that creates the crate or feature
  (`keitora-probe-counters` in 003, `keitora-loadgen` in 010, the `tracy` step in 005). Stage 001
  adds only the harness-perf CI step and the script changes.
- 004's instrumentation list in the task brief named `keitora-stream` and `keitora-terminal`; the
  plan (04) says neither needs a counter. `keitora-stream` gets only Tracy zones and the dependency
  in 005, and `keitora-terminal` is untouched.

Implementation is SEQUENTIAL: finish and validate a stage, commit it, then start the next. Never
start a stage while the previous one fails validation. A stage that would need anything the
environment rules below forbid stops and reports instead of improvising.

## Test rigor

- New Rust logic ships with `#[cfg(test)]` tests in the same commit as the logic (AGENTS.md).
  Each stage file names the tests it owns; they are the minimum, not the ceiling.
- `cargo test --workspace` and `yarn test` must stay green at every commit. Per stage, run the
  targeted `cargo test -p <crates>` named in the stage plus `cargo build --workspace` and clippy.
  Run the full `cargo test --workspace` at the end of stages 004, 007, 010 and 011, and whenever a
  stage changes a type shared by many crates. Run `yarn test` once in stage 011 and whenever a
  stage touches TypeScript (none is expected).
- Feature-gated code is tested the way CI does: `cargo test --workspace --lib --bins --features keitora-harness/perf,keitora-harness/screenshot`
  (Windows) whenever a stage touches code behind `perf`; add a test-name filter after the command
  to narrow it. Do not use `cargo test -p keitora-app --features perf`: `-p` resolves shared
  dependencies differently from the workspace build and rebuilds dozens of crates.
- Pure logic goes into small functions that tests call without a window, a clock, a process or the
  network (schedules, slope math, parsers, selection rules, report shapes). Tests never start
  herdr, never copy system binaries (`cmd.exe` and the like), never run CLI-named fakes with
  `/D /C`-style arguments, and never write outside a temp folder under `D:/scratch/perf237-tmp`.
- Update every existing test and literal broken by a signature or struct change in the same stage,
  so each commit compiles and passes.
- Before each commit: `cargo fmt --all --check`; `git grep -nE '#[0-9]{3,4}' -- <changed files>`
  must be empty (the `plans/` folder is exempt); `git log -1 --format=%B | grep -E '#[0-9]'` must
  be empty. The pre-commit hook runs `cargo check`; never skip hooks.

## AGENTS.md rules (repeated because they bite)

- No plan or task identifiers in code, comments, test names, fixtures, README text or commit
  messages: no `#NNNN`, no "Stage N", no `plans/...` paths in source. Say what and why on their own
  terms. The stage files say "per 04" for you; the code must not.
- Placeholder names only: `proj`, `other-proj`, `my-game`, `shared-tools`, `projectA`, `keitora`;
  worktrees `main`, `alpha`, `bravo`, `charlie`, `wt`, `wt-1`; users `me`, `x`, `u`;
  paths `D:/repos/proj`, `D:/scratch`, `C:/Users/x/...`; people `Alice`, `Bob`. The scale world's
  `proj-01` .. `proj-11` are placeholders. Never name the private reference tool or real
  projects, repos, worktrees, machines or people, in code, docs, fixtures or commit text.
- Commit messages: Conventional Commits `type(scope): description`, no trailing identifiers, and
  this trailer exactly: `Co-Authored-By: Claude Opus 5.5 <noreply@anthropic.com>`.
- Do not edit the plan documents during implementation (stage 011 creates `results.md` and the
  follow-up draft, which are new files in the plan folder).

## Environment rules (all stages, no exceptions)

1. Every cargo, test, harness or script command runs with every `HERDR_*` and `XDG_*` variable
   removed, and with `TMP` and `TEMP` set to `D:/scratch/perf237-tmp`. Shell state does not persist
   between tool calls, so repeat this prefix in every call (PowerShell):

   ```powershell
   Get-ChildItem Env: | Where-Object { $_.Name -like 'HERDR_*' -or $_.Name -like 'XDG_*' } | ForEach-Object { Remove-Item "Env:$($_.Name)" }
   New-Item -ItemType Directory -Force 'D:/scratch/perf237-tmp' | Out-Null
   $env:TMP = 'D:/scratch/perf237-tmp'; $env:TEMP = 'D:/scratch/perf237-tmp'
   ```

   (The lane shell sits inside a live herdr pane, so these variables are inherited unless removed.)
2. Empty `D:/scratch/perf237-tmp` only by its exact path, and only the contents you created. Never
   touch C:'s `%TEMP%`, never bulk-delete any temp folder. If `D:` has under 150 GB free, delete
   your own `target/debug/incremental` before building.
3. Never run the app on the real home. Never touch the live herdr: no start, stop, restart,
   attach or kill, and no gated `KEITORA_HERDR_BIN` test. Never kill a process by image name; by
   PID only, of a process you started.
4. No perf suite runs, no loadgen runs, no isolated herdr runs, no `--live` runs, no scale home
   seeding and no `perf session-start`/`perf resume` during implementation. The only runs are:
   unit tests, builds, clippy, cross-check, `pwsh` parse checks, and short harness smoke
   invocations on the Demo (mock) world when a stage needs one to validate a new suite's report
   shape. Smoke form, so `baselines.json` is never written:

   ```powershell
   pwsh scripts/perf.ps1 --only <suite> --runs 1 --warmup 0 --no-confirm --update-baselines --baselines D:/scratch/perf237-tmp/smoke-baselines.json --out D:/scratch/perf237-tmp/smoke-<suite>
   ```

   `git status` must show `tools/keitora-perf/baselines.json` unchanged afterwards. Suites that
   need more than this (a herdr server, a scale home, the loadgen, five minutes of soak) are
   checked by unit tests and, where the stage says so, by a direct short harness invocation; they
   are not run as suites.
5. A stage that would need anything beyond rule 4 stops and reports to the caller; the rules are
   never widened on the implementer's own judgment.
6. After each stage commit, update `WORKFLOW_STATE.json` (git-ignored, one per worktree, at the
   repo root): set `implementation_progress.current_stage` to the next stage id, append the
   finished stage to `completed_stages` (or to `failed_stages` with the reason), set `stage_detail`
   to one line, and refresh `last_updated`. Do not create other workflow state files.

## Testing stage (after stage 011; not implementation)

The implementer stops after 011 and reports. The Testing stage runs the measurements. It has
exactly two human pauses, both decided by the user, never assumed:

1. **Quiet window 1** - chosen by the user (agents paused, no builds, no games). In it, in this
   order: the A/B (`scripts/perf-ab.ps1`, plan 01; building the scratch worktree and both builds
   are part of the window), then the re-baseline from a clean tree
   (`pwsh scripts/perf.ps1 --update-baselines --runs 10`, no `--only`, no `--live`) followed by one
   default gate run, then seeding the new mock suites per plan 02's stable-only rule (including
   `soak-scale` with `--runs 5 --warmup 0`). Baseline and table edits from this window are
   committed as `perf(baselines)`-style commits without identifiers.
2. **The user's one isolated-run go-ahead** - asked once at the start of the isolated part, and
   re-confirmed if the machine is busy then. It covers: creating the scale home
   (`keitora-test-home create --world scale <DIR>`), `--live scale-home` suites including
   `session-start-scale-home` and `scale-home-resume`, the isolated typing re-record
   (`--live isolated-patched --only focus-typing-isolated-patched --update-baselines --runs 10`),
   and the loaded suites (`--load <profile> --confirm-quiet`, plus the isolated redraw one). The
   loaded suites are also quiet-machine runs: the agent passes `--confirm-quiet` only after the
   user has said the machine is quiet, never earlier and never "to try it". On Windows `perf.ps1`
   brackets every `--live` run with `live-snapshot.ps1`.

If the user has not answered a pause, report the work as done up to that pause and do not run.
`results.md` (scaffolded by 011) is filled from scrubbed outputs at Finalization, then the private
artifact is built and the follow-up tasks are created from it.
