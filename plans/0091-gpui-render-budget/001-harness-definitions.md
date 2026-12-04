# 001 — harness definitions, seeded on the unoptimised tree

**Goal.** Every measurement this task will be judged by exists, and has a baseline, before any
optimisation lands (V11). No behaviour change to the app outside perf builds.

**Prerequisites.** Proposal D9–D11, V3, V4, V11, V12. Read `gpui/perf/README.md`,
`gpui/perf/src/suites.rs`, `gpui/app/src/live_perf.rs`, `gpui/app/src/board_perf.rs`,
`gpui/app/src/cli.rs`, `gpui/app/src/main.rs`.

## Implementation

1. **Startup phases** (`perf` feature only; the stamps compile to nothing otherwise). A small
   `startup_phases` recorder (a `OnceLock`/static list of `(name, process age)` taken with
   `live_perf::proc_stats::since_start`) stamped at: `main` entry, before and after
   `gpui_kit::application()` (… `with_assets`), after `gpui_kit::init`, after fonts, after theme,
   after the backend is built, window opened (inside the `open_window` closure, first line), first
   root render (first `render` of the root view), `loaded`, `first_frame`. The startup report (rail
   and focus `--startup-perf`, and the board run) writes them under `startup.phases` as an ordered
   object of ms. Pure helper with tests: phases are kept in call order, a repeated name keeps the
   first stamp, and the JSON is ordered.
2. **Board first-frame stamp aligned** with the rail's: "two frames after loaded" (the rail's
   `on_next_frame` inside `on_next_frame`, `live_perf.rs:268-273`) instead of one
   (`board_perf.rs:213-233`).
3. **`live.group_renders_per_s` one-sided:** remove `.steady()` from it in `live()` (lower is
   better). Update the suites test that asserts its two-sidedness, if any.
4. **`rail-idle-pulsing`:** `live("rail-idle-pulsing", "rail", 0, false)` but with metrics: gated
   `live.group_renders_per_s` (one-sided), info `live.cpu_percent_of_one_core`; checks as `live()`
   (reduced_motion false, tick 0, 12 groups open). Make `live()` take the metric set from its
   caller or add a small builder; keep the existing suites' metrics identical.
5. **`all-surfaces`** (D10): app flag `--all-surfaces` (only valid with `--startup-perf --view
   focus`; parse test). After the startup report's first frame, the run: shows the board (the
   shell's `show_view(View::Board)`), waits for `board.loaded()`, records `board.first_show_ms`
   (info; the time from the switch to the board's loaded frame), shows Focus again, raises one
   toast (`toast::show`, an `Info` "perf" toast), opens the selected lane's worktree menu through
   the same path a right-click uses if one is reachable without synthesising input, else skips
   the menu and says so in the report (`all_surfaces.menu: false`), then settles 1.5 s and samples
   `memory_all_surfaces.private_working_set_mib`. Suite `all-surfaces`: args `--startup-perf
   --view focus --scenario large --all-surfaces`; gated metric
   `memory_all_surfaces.private_working_set_mib` (Unit::Mib, `.budget(MEMORY_BUDGET_MIB)`), info
   `board.first_show_ms`; checks scenario, view, reduced_motion false, `all_surfaces.board_shown`
   true, `all_surfaces.toast_shown` true.
6. Add both suites to `mock_suites()`, update the suite-list tests and the README's table.
7. **Seed:** build and run `pwsh scripts/gpui-perf.ps1 --update-baselines --runs 10 --only
   'board,rail-idle-pulsing,all-surfaces'` (the board's first frame changes definition;
   the others are new). Then `pwsh scripts/gpui-perf.ps1 --only
   'rail-live-large,focus-live-large' --runs 3 --no-confirm` to show the one-sided change didn't
   break anything. Record the seeding command and the board's old/new first-frame values in
   `plans/0091-gpui-render-budget/perf.md` (create it, with a "Definitions" section).

## Validation

- `cargo test -j 4 -p keitora-gpui -p keitora-gpui-perf` (with and without `--features
  keitora-gpui/perf`); clippy as in `000-prompt.md`.
- The seeded `baselines.json` contains the three suites; `--list` shows them.

## Commits

1. `perf(gpui-perf): startup phases, an every-surface memory suite and an idle-pulse suite`
2. `chore(gpui-perf): seed the new suites and the aligned board first frame` (only
   `gpui/results/baselines.json` and `perf.md`; the message says why the board's first frame moved).
