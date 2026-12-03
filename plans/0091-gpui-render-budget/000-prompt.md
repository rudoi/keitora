# 0091 — whole-app render and idle budget: implementation entry point

Proposal: `plans/0091-gpui-render-budget.md` (D1–D13, then the binding revisions V1–V13, which win
where they conflict). Branch: `llm/andrew/keitora/0091-gpui-render-budget` (from local trunk
`gpui-poc`; local only, never pushed). Prototype: `prototype/demand-vsync` (`eaf8bd5`).

**Sequential.** Each stage builds, passes its tests, is measured where it touches perf, and is
committed before the next. New logic ships with `#[cfg(test)]` coverage in the same commit
(`/tdd`: red, green, one slice at a time). Builds use `-j 4`. Nothing touches herdr: mock sources
only. Never write under `%USERPROFILE%\.keitora`. Kill processes only by their own PIDs.

| Stage | Goal | Commit |
|---|---|---|
| 001 harness definitions | startup phases, board stamp aligned, `group_renders` one-sided, `rail-idle-pulsing` + `all-surfaces` suites; seeded on the unoptimised tree | `perf(gpui-perf): startup phases, an every-surface memory suite and an idle-pulse suite` + a `chore(gpui-perf)` baseline commit |
| 002 demand vsync | vendored `gpui-pre-windows` with patch 0001 (V2 frame sources, V4 `debug_state`), patch set docs and `apply.ps1`, workspace `exclude`, lint-staged skip, `env.vsync` check, presents/paints per second | `perf(gpui): frames on demand on Windows, so an idle window costs nothing` |
| 003 scene pulses | rail pulses as scene-animated SVG sprites; the per-group driver, `levels_now`, `PulseEpoch` gone; pane spinner as a scene rotation | `perf(gpui): animate the rail's pulses in the scene instead of re-rendering groups` |
| 004 rail tick | groups rebuilt only when their inputs changed; `RailDock` cached view; `focus_target`/`board_inputs` on change only; `Cache` reuse only if the profile shows it | `perf(gpui): keep stats and unrelated updates out of the rail's group rebuild` |
| 005 startup | single theme build, lazy `BoardView`, deferred clip cleanup, right-sized brand mark, and whatever else the phases show | `perf(gpui): take theme, board, clip cleanup and the brand mark off the startup path` |
| 006 results | interleaved A/B, `perf.md` before/after per P8 budget, drift verdict, FRICTION notes, locking in improvements | `docs(gpui): render budget results and the rail drift verdict` + `chore(gpui-perf)` baselines |

Validation per stage: `cargo test -j 4 -p keitora-ui-model -p keitora-ui-backend -p keitora-gpui
-p keitora-gpui-perf`, `cargo clippy -j 4 -p keitora-gpui -p keitora-gpui-perf --all-targets -- -D
warnings` (and with `--features keitora-gpui/perf,keitora-gpui/screenshot`), then the stage's perf
check. At the end: `cargo fmt --all --check`, clippy plain and with the features over the workspace,
`cargo test --workspace -j 4`, `yarn test`, and a full `pwsh scripts/gpui-perf.ps1 --runs 3` PASS.

Commit messages: Conventional Commits, no task or stage numbers, no `plans/` paths, ending with
`Co-Authored-By: Claude Opus 5.5 <noreply@anthropic.com>`. The local denylist hook is fixed, never
bypassed. `WORKFLOW_STATE.json` is updated at every stage transition and commit.
