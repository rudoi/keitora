# 02 — `scale` mock scenario and new mock suites

## Purpose

Add a realistic-spread mock world (`scale`, `scale-2x`) and the new mock suites that run on it, so
typing, switching, rail scroll, resize and memory slope are measured at 11 projects × 4–7
worktrees on the Demo backend.

## Context it depends on

- Source proposal: [../0237-perf-baseline-at-scale.md](../0237-perf-baseline-at-scale.md) (sections "2. `scale` scenario (mock)", "3. New mock suites").
- Index and global decisions: [00-index.md](00-index.md).
- Counters (`rows_rebuilt`, pump split) come from [04-counters-and-tracing.md](04-counters-and-tracing.md); implement 04 first.
- Baseline seeding and fingerprint rules: [01-baseline-ab.md](01-baseline-ab.md).
- The hidden mock load panes built here are reused by [05-load-track.md](05-load-track.md).

## Verified starting point (code as it is today)

- `crates/keitora-demo/src/scenario.rs`: `SCENARIOS: [&str; 5]` (line 19); `Scenario::named` special-cases `"large"` then reads JSON `FIXTURES` (305); `Scenario::large()` (317–464) builds 12 projects (`proj-01` has `LARGE_BOARD_WORKTREES`=12 and the 200-task board, the other 11 have 8 = 100 worktrees), keyed `proj-NN`, lane key `proj-NN/<worktree>`, worktree names `main, alpha, bravo, charlie, wt-4…`. A running index `i` over all worktrees drives state (`i % 23 == 22` Missing, `i % 17 == 16` terminated, `i % 5` state). Tests iterate `SCENARIOS` (634, 748).
- `--scenario` on every harness subcommand is `LookArgs.scenario`, validated by `PossibleValuesParser::new(SCENARIOS)` (`tools/keitora-harness/src/cli.rs:835`). Adding names to `SCENARIOS` is all the CLI needs. `perf typing` takes `LookArgs` through `DrivenArgs`, so it already accepts `--scenario`, `--expanded`, `--tick-ms`, `--width`, `--height`, `--font-size`.
- `tools/keitora-perf/src/suites.rs`: hard-coded 12 at `large_all_groups()` (222–227), `live()` check `expanded_groups` (322), `rail-drag` check `groups` (524), and tests at ~763, ~815, ~821, ~835, ~893. `keitora-perf` has no dependency on `keitora-demo` today.
- `perf live` / `perf startup` reports already carry `groups`, `expanded_groups`, `lanes_shown`, `scenario`, `view`, `tick_ms` (`tools/keitora-harness/src/live_perf.rs`, `Report::finish`, written through `crate::perf::emit_report` to `--perf-out`). Typing/smoke reports are `keitora_probe::typing::Results` (`runs[]` of `RunResult{repeat,hops,values,notes}`, `env` a string map) written by `drive::write_report`; repeat 0 is the pooled row. Metric paths use `runs[repeat=0].hops.<hop>.p50`.
- `FocusShell`: `MAX_PANES = 4` (`crates/keitora-app/src/focus/mod.rs:120`); `acquire()` evicts the least recently used non-shown pane at the cap. `MAX_LOAD_PANES = 3` (`cli.rs:72`) = `MAX_PANES` minus the typed pane.
- `focus/probe.rs`: `show_lane` (120) calls `RailView::select_lane` (`rail/mod.rs:1308`) and waits only for `target().lane.key`. That is the same method the rail's lane click handler calls (`group.rs:2071`: `on_click(c.h.click(move |r, cx| r.select_lane(&k, &n, cx)))`), so "drive selection through the click handler" means calling `RailView::select_lane`; mouse events are not synthesised. `open_load_panes` (279) opens up to `n` other eligible lanes (not terminated, a pane possible) across projects and returns to the typed lane; it needs a bare prompt on each (the mock shell gives one).
- Existing stamps: `PaneObserver` (`focus/pane.rs:284`) has `model_applied`, `painted(version, t)` (the frame callback after a paint), `drawn(&DrawStamps)`; `stamps_paints()` must be true for the paint to be stamped. `FocusShell::observe_panes` hooks every current and future pane. `DrawStamps` (`focus/frame_trace.rs`) has `prepaint_start/end`, `paint_end`, `presented`, `line_misses`. Existing hops include `ui_prepaint`, `ui_prepaint_to_paint_end`, `ui_read_to_presented`; the count `ui_line_misses` is also reported.
- The mock terminal is `keitora_terminal::source::mock::MockSource` (`FocusShell::mock()`); its hooks `push_bytes(lane_key, bytes)` (raw bytes into the lane's stream), `set_app_mode(lane, alt, mouse)`, `stream_offset(lane)`, `calls(lane)` (includes `MockCall::Resize`). `MemServer` retains every pushed byte forever (see Soak).
- `--load-panes` is rejected unless `--terminals isolated-patched` (`cli.rs:1293`); load loops are real cmd text (`drive::load_cmd`) that the mock shell cannot run; cli tests that pin this rejection are at `cli.rs:~2163–2170`.
- `keitora-perf` runs each suite as `keitora-harness <args> --perf-out <file>` (`main.rs::run_once`), 180 s default timeout (`--timeout`, one value for all suites), `--runs` (default 5) measured runs plus `--warmup` (default 1) discarded, round-robin. `--update-baselines --only <suite> --runs 10` is allowed for mock suites. Every mock suite already gets the Windows `env.vsync` check through `platform_checks`. A unit test requires every default suite to gate at least one metric (`suite_names_and_metric_paths_are_unique_and_every_suite_gates_something`).

## Design

### `scale` and `scale-2x` scenarios

Needs new code (`crates/keitora-demo/src/scenario.rs`).

- Extract the body of `large()` into `fn generated(counts: &[usize], board: bool) -> Scenario`. `large()` becomes `generated(&LARGE_COUNTS, true)` with `LARGE_COUNTS = [12, 8, 8, 8, 8, 8, 8, 8, 8, 8, 8, 8]`; its output must stay byte-identical (the existing `large_*` tests and the recorded baselines depend on it). The project loop uses `counts[p]` instead of the `p == 0` special case; the board (`large_board`, `tasks`, `reservations`, `deps`, `large_diff`) is built only when `board` is true and only for project 0.
- The scale counts are **not** defined here. `SCALE_WORKTREE_COUNTS: [usize; 11] = [4, 5, 6, 7, 4, 5, 6, 7, 5, 6, 7]` (62 worktrees, 11 projects, `proj-01`…`proj-11`) is defined once, in `crates/keitora-surfaces/src/world.rs`, by [03-scale-home.md](03-scale-home.md) ("World"); `keitora-demo` already depends on `keitora-surfaces` (so does `tools/keitora-test-home`), and `scenario.rs` imports it. `Scenario::scale()` = `generated(&SCALE_WORKTREE_COUNTS, false)`: no task store, no large diff, `active = proj-01`, everything else as `large()`.
- `scale-2x` = the same 11 projects with every `SCALE_WORKTREE_COUNTS` entry doubled: `[8, 10, 12, 14, 8, 10, 12, 14, 10, 12, 14]` (124 worktrees; computed from the constant, not restated). It is built by `Scenario::scale_2x()`; no default suite uses it (it is for `--scenario scale-2x` experiments and the scenario test); it must still satisfy the same invariants.
- **Why the upper bound is covered.** The target range is about 45 to 77 worktrees. The existing `large` world (12 projects, 100 worktrees) already exceeds 77, and the existing default mock suites (`rail-live-large`, `focus-live-large`, `grid-live-large`, `focus-startup-large`, `rail-startup-*`) run on it, so the over-the-top case is measured by suites that already have baselines. `scale` (62) is the realistic middle; `scale-2x` (124) stays opt-in, for stress runs and experiments only.
- `SCENARIOS` becomes `[&str; 7]` (`"normal", "large", "offline", "cold", "recovering", "scale", "scale-2x"`); `Scenario::named` maps `"scale"` and `"scale-2x"` like `"large"`.
- Add `pub fn shape(name: &str) -> Option<Shape>` (`Shape { projects: usize, worktrees: usize }`, counted from `Scenario::named(name)`) and re-export it from `keitora-demo`'s `lib.rs`. This is how the suites learn the expected counts.
- Tests (`#[cfg(test)]`, same file): scale has 11 projects named `proj-01..proj-11` with the exact `SCALE_WORKTREE_COUNTS` counts (total 62), scale-2x has 124, both deterministic (`==` on two builds), neither repeats a pid or branch (generalise `large_never_repeats_a_pid_branch_or_current_task` over the three generated scenarios), and `large()` still has 12 projects / 100 worktrees.

### Expected counts flow from the scenario to the suites

Needs new code (`tools/keitora-perf`).

- Add `keitora-demo = { path = "../../crates/keitora-demo" }` to `tools/keitora-perf/Cargo.toml` (light: no GPUI).
- In `suites.rs` replace `large_all_groups()` with `all_groups(scenario: &str) -> String` (`proj-01,…` for `shape(scenario).projects`) and give `live()`, `startup()` and the new builders a `scenario` argument. Every `json!(12)` becomes `json!(shape(scenario).projects)`; `rail-drag`'s `groups` check uses `shape("large").projects`. The tests at ~763–895 read the same helper (`shape("large")`), so no literal 12 remains in the file. `lanes_shown` (62 for scale) comes from `shape(...).worktrees`: `perf live`'s `lanes_shown` counts every lane of an expanded group, so it equals `shape().worktrees` when all groups are expanded.
- Existing `large` suites keep running on `large` (their baselines are unchanged).

### New harness commands and flags

All needs new code unless marked reuse. All run under the `perf` feature only (like the existing `perf` runs); extend the cli tests that enumerate `Measure` variants (`cli.rs` ~1686–1691 and ~2673) and `Measure::refuses` (focus-view-only runs refuse `--view rail`, and `rail-scroll` refuses everything but `--view rail`).

| Command | Status | Flags |
|---|---|---|
| `perf typing` | extend | `--load-panes N` now allowed with `--terminals mock` (relax `cli.rs:1293` to `Mock \| IsolatedPatched`, flip the `["perf","typing","--terminals","mock","--load-panes","1"]` entry of the cli test from rejected to accepted); new `--screen normal\|dense\|dense-stream` (default `normal`); new `--pointer-over-pane` (valid only with `--screen dense` or `dense-stream`; parks the pointer over the typed pane, see below) |
| `perf switch` | new | `--mode warm\|cold` (required), `--switches N` (default 40, 1..=200); takes `PerfArgs` (`--view`, `--perf-out`, look and terminal flags) |
| `perf rail-scroll` | new | `PerfArgs` only |
| `perf resize` | new | `--steps N` (default 30, 1..=200), `--load-panes N`; takes `PerfArgs` |
| `perf live` | extend | `--flood-panes N` (0..=3, default 0; focus view and mock terminals only), `--sample-secs S` (default 15, 1..=60) |

New code lives in `tools/keitora-harness/src/scale_perf.rs` (`SwitchRun`, `RailScrollRun`, `ResizeRun`, each a `Scenario` like `DragRun`) and `tools/keitora-harness/src/mock_load.rs` (load and flood generators). `eligible_lanes(shell, cx) -> Vec<(project, worktree)>` is extracted from `open_load_panes` (same filter: not terminated, not the typed lane, pane possible) in `focus/probe.rs` and re-exported through `harness::focus::probe`; `open_load_panes` calls it (reuse).

### Hidden mock load panes (TUI-style redraws)

New code (`mock_load.rs`, harness only). Lets `--load-panes` work on the mock for typing, resize and (via 05) the loaded suites.

- Open: `open_load_panes(shell, n, …)` as today (reuse), then for each load pane `MockSource::set_app_mode(lane_key, true, false)` (alternate screen, so the prompt and the typed pane are untouched).
- Drive: `fn tui_frame(seq: u64, cols: u16, rows: u16) -> Vec<u8>`, pure and deterministic: `ESC[H`, then for each row `ESC[{row+1};1H`, a foreground `ESC[38;5;{16 + (row*7 + seq/4) % 216}m`, and `cols` columns of text (`│ task {row:02} {spinner} {bar…}` padded; the spinner is `|/-\` by `seq % 4`, the bar and counters embed `seq`), repainted only on rows where `(row + seq) % 2 == 0` (about half the screen changes per frame), then `ESC[0m`. `cols`/`rows` are the load pane's model size at start.
- Cadence: one background-executor task per load pane, `cx.background_executor().timer(33 ms)` loop (30 Hz), each tick `MockSource::push_bytes(lane_key, &tui_frame(seq, cols, rows))`; stops on a shared stop flag (`Rc<Cell<bool>>`) and calls `set_app_mode(lane, false, false)` when the run ends. A shared `Rc<Cell<u64>>` counts frames pushed.
- Mock typing flow: in `drive::start_typing`, when `terminals == Mock` and `load_panes > 0`, call the mock load start in place of `start_load` (which types real cmd text) and the stop in place of `wait_load`. Report on the pooled row: `values.load_panes` (panes opened, equals the flag) and `values.load_frames` (frames pushed in the run); `typing_env` writes `env.load_panes` for every terminal kind (today only isolated), plus `env.scenario` and `env.expanded_groups` (strings).

### Dense and streaming typing in mock mode

New code (`drive.rs`, `mock_load.rs`).

- `--screen dense`: after each repeat's gate (`cls & echo RDY`, which leaves the prompt within the first rows), fill rows 8 through `rows-1` of the typed pane with `MockSource::push_bytes` wrapped in save/restore cursor (`ESC 7` … `ESC 8`): each row is `cols/8` eight-column words, each word in its own 256-colour foreground by `(row, word)`, so the cursor, the prompt and the typed area (rows 0–7, enough for 300 keys wrapped at 200 columns) are untouched and `typing_start` still finds the prompt. Typing then runs as today.
- `--screen dense-stream`: the same fill, plus a 30 Hz task for the whole repeat repainting the bottom 6 rows of the fill (`ESC 7 … ESC 8` each frame, text embeds `seq`) so the shown pane keeps receiving output while keys echo. Mock server retention does not matter for these (no memory metric).
- `--pointer-over-pane`: before the first key, inject one window mouse-move event (the same input the pane tests' `move_to` helper dispatches) at the centre of the dense fill, so `PaneView`'s pointer position is set and `after_output` marks the hover stale on every echo and every stream frame; the pointer is never moved again during the run. Every output frame then rereads the link under the pointer and rescans the row (`link_row_scans`, [04](04-counters-and-tracing.md)); without the flag no pointer is over the pane and the scan never runs. The pooled row gains `values.link_row_scans_per_s` (the delta of the `link_row_scans` counter over the repeat divided by the repeat's seconds from first key to last echo) and `values.pointer_over_pane` (0 or 1). The suite is `focus-typing-dense-hover` (`--screen dense-stream --pointer-over-pane`); it judges the link-hover rescan of [07](07-improvement-map-and-results.md) item 22 and is `info` only, so it is opt-in (rule 3 of the gating rule).
- Grid: the suites ask for at least 200×60 with `--font-size 8 --width 1400 --height 800` (starting values; if the visible grid is outside the check range, adjust width/height once and commit the values in the suite table). The visible grid is reported as numbers on the pooled row: `values.grid_cols`, `values.grid_rows` (new; `env.visible_grid` stays the string).
- New hop (reuse of existing stamps, new table row): in `focus/frame_trace.rs` add `("ui_prepaint_start_to_paint_end", at::prepaint_start, at::paint_end)` to `HOPS` (array length 14 → 15). It is the proposal's `paint_us`: milliseconds with microsecond resolution (the existing `Stats` rounding), no new unit.
- `rows_rebuilt`: per echoed key, the number of grid rows `TermModel::snapshot_update` rebuilt, read from the `rows_rebuilt` counter of `keitora-probe-counters` (04) as a delta over the repeat divided by `keys`. Written on the pooled row as `values.rows_rebuilt_per_key`. Until 04 lands this metric is absent and the suite must not list it (a missing gated metric is a broken run). `ui_line_misses` (rows shaped at prepaint, already reported) stays info.

### Switch suites

New code (`scale_perf.rs::SwitchRun`, plus a `PaneObserver` impl `SwitchProbe` in `focus/probe.rs`). Command line:

`perf switch --view focus --terminals mock --scenario scale --expanded <all 11> --tick-ms 250 --mode warm|cold --switches 40`

- Lane list: `eligible_lanes()` in rail order, the first 4 (warm) or 8 (cold). With `scale` the first 8 span `proj-01` and `proj-02`, so the cycle includes cross-project switches.
- Warm: first open the 4 lanes (`open_load_panes(shell, 3, …)` leaves the typed lane plus 3 held panes = `MAX_PANES`), then cycle those 4 in order for `--switches` switches; every target pane is already held (`cold_opens == 0`).
- Cold: cycle 8 lanes in a fixed order for `--switches` switches; with a 4-pane LRU every target was evicted since its last visit, so every switch opens a pane (`cold_opens == switches`; the first lap opens lazily too).
- One switch: wait until idle (the previous target shown, 150 ms settle), arm `SwitchProbe`, take stamp 1 = `Instant::now()` immediately before `RailView::select_lane(project, worktree)` (the click handler's body), wait for `target().lane.key == want` and the probe's stamp, up to `SWITCH_TIMEOUT` (5 s; a timeout counts in `switch.timeouts`).
- Stamp 2 (`SwitchProbe`, installed with `shell.observe_panes` so a cold pane is covered): `stamps_paints()` is true while armed; `model_applied` records the first version at which `typing_start(model)` is `Some`; the first `painted(version, t)` with `version` at or above that (any version for a warm pane, which already has its prompt) gives `to_painted = t - stamp1`. `drawn(&DrawStamps)` of that same draw gives `to_presented = presented - stamp1` (the Present return, which the typing suites gate because `painted` is frame-callback quantised). Hidden panes do not render, so the first stamped paint after the click is the target's.
- `cold_opens` is counted before each click: the target key is not in `FocusShell::lanes()` held panes.
- The report is a plain JSON object through `crate::perf::emit_report` (like `perf live`): `scenario`, `view`, `mode`, `tick_ms`, `groups`, `switches`, `cold_opens`, `switch.timeouts`, and `switch.to_painted` / `switch.to_presented` as `stats_json(frame_stats(...))` objects (`n`, `mean_ms`, `p50_ms`, `p95_ms`, `p99_ms`, `max_ms`).

### Soak

New code (`live_perf.rs`, `mock_load.rs`; extends `perf live`).

Command: `perf live --view focus --terminals mock --scenario scale --expanded <all 11> --tick-ms 250 --seconds 300 --flood-panes 1 --sample-secs 15`.

- Before the 2 s `WARMUP`, `PerfRun`'s task makes a `Wake`, opens `--flood-panes` lanes with `open_load_panes`, and starts the flood: 30 Hz, each frame repaints one row (at most 160 bytes, `seq` embedded) on the alternate screen, so scrollback never grows and the frame count, not the byte count, is the load.
- Every `--sample-secs` seconds from the start of the window (t = 0, 15, …, 300; 21 samples) record `t_s`, `mib` (the cross-platform `memory_mib` of [04](04-counters-and-tracing.md)'s `ProcessProbe`: private working set on Windows, `phys_footprint` or RSS on macOS, `Pss` or RSS on Linux; not the Windows-only `proc_stats::memory()`) and `mock_retained_mib` (sum of `MockSource::stream_offset(lane)` over the flooded lanes, in MiB).
- Slope: using samples with `t_s >= 60` (17 samples; the first minute is allocator ramp-up), `y = mib - mock_retained_mib`, ordinary least squares of `y` on `t` in minutes: `slope = Σ(t-t̄)(y-ȳ) / Σ(t-t̄)²`, MiB per minute. Raw slope (without the subtraction) is reported next to it. Subtracting the retained bytes is required because `MemServer` keeps every byte it is pushed, so the mock itself grows with every flood frame.
- If the probe returns `Unsupported` for any sample, `mib` is `null` for it and `soak.slope_mib_per_min`, `soak.raw_slope_mib_per_min` and `soak.end_mib` are `null`; the check treats that as missing-only-on-that-OS (shown `n/a`, info, not broken; see [04](04-counters-and-tracing.md)). The report carries `soak.memory_source` (the definition used) and the top-level `memory_source`. Baselines are per machine, so the definitions differing between OSes does not matter.
- Report fields: `soak.samples` (array of `{t_s, mib, mock_retained_mib}`), `soak.memory_source`, `soak.samples_n`, `soak.flood_panes`, `soak.flood_frames`, `soak.slope_mib_per_min`, `soak.raw_slope_mib_per_min`, `soak.end_mib`. The existing `live.*`, `memory_after_live` and `tick_cost` fields are still written.
- The mock soak is deliberately small: one flood pane repainting one row at 30 Hz, so the mock's retained bytes stay tiny and subtracting them is exact enough. It measures the app's own growth, not terminal throughput. `soak-scale` runs 5 minutes, so it needs its own timeout: new `Suite.timeout_s: Option<u64>` (soak: `Some(420)`), used by `run_once` in place of `--timeout` when set.

### New suites (all `Source::Mock`)

`UNIT`s: `Ms` (floor 0.05 ms), `Mib`; new units added to `Unit`: `MibPerMin` (label `MiB/min`, floor 0.5) and `Count` (label `count`, floor 0.5). Every suite also carries the standard `Check::Eq("scenario", …)` and the Windows `env.vsync` check from `platform_checks`. `G` = gated, `I` = info. "All 11" = `all_groups("scale")`. Typing builders extend the existing `typing()` function with extra args and checks; its metric list (all `ui_*` hops, `frame_read_to_painted`, `t0_to_painted`) is kept.

| Suite | Harness arguments | Metrics (path, unit) | Checks that mark a broken run |
|---|---|---|---|
| `focus-switch-warm` | `perf switch --view focus --terminals mock --scenario scale --expanded <all 11> --tick-ms 250 --mode warm --switches 40` | G `switch.to_painted.p50_ms` Ms; I `switch.to_painted.p95_ms`; I `switch.to_presented.p50_ms`; I `switch.to_presented.p95_ms` | `scenario`=scale, `mode`=warm, `groups`=`shape("scale").projects`, `reduced_motion`=false, `tick_ms`=250, `switch.timeouts`=0, `switch.to_painted.n` at least 40, `cold_opens`=0 |
| `focus-switch-cold` | same with `--mode cold` | same four | same, `mode`=cold, `cold_opens`=40 |
| `focus-typing-scale` | `perf typing --terminals mock --scenario scale --expanded <all 11> --tick-ms 250 --load-panes 3 --keys 300 --runs 1` | G `runs[repeat=0].hops.ui_read_to_presented.p50` Ms; I its p95 and the existing info hops | existing typing checks (`repeats_flagged`=0, `repeats_pooled` at least 1, `env.present`), `env.scenario`="scale", `env.expanded_groups`="11", `env.load_panes`="3", `runs[repeat=0].values.load_panes`=3, `runs[repeat=0].values.load_frames` at least 300 |
| `focus-typing-dense` | `perf typing --terminals mock --scenario scale --expanded <all 11> --tick-ms 250 --screen dense --font-size 8 --width 1400 --height 800 --keys 300 --runs 1` | G `…ui_read_to_presented.p50` Ms; G `…hops.ui_prepaint_start_to_paint_end.p50` Ms (`paint_us`); G `runs[repeat=0].values.rows_rebuilt_per_key` Count; I `…ui_read_to_presented.p95`, `…ui_line_misses.p50` | typing checks, `env.scenario`, `values.grid_cols` between 200 and 240, `values.grid_rows` between 60 and 80 |
| `focus-typing-dense-stream` | same with `--screen dense-stream` | same | same |
| `rail-scroll-scale` | `perf rail-scroll --view rail --scenario scale --expanded <all 11> --tick-ms 0` | G `draw.p50_ms` Ms; G `group_renders_per_frame.mean` Count; I `draw.p95_ms`; I `frame_deltas.p50_ms`, `frame_deltas.p95_ms` | `scenario`, `view`=rail, `groups`=11, `expanded_groups`=11, `lanes_shown`=`shape("scale").worktrees`, `reduced_motion`=false, `draw.n` at least 100, `reached_bottom` true |
| `focus-resize` | `perf resize --view focus --terminals mock --scenario scale --expanded <all 11> --tick-ms 250 --load-panes 3 --steps 30` | G `resize.step_draw.p50_ms` Ms; I `resize.step_draw.p95_ms`; I `resize.step_total.p50_ms` | `scenario`, `view`=focus, `resize.steps`=30, `resize.reflow_requests` at least 1, `load_panes`=3 |
| `focus-typing-dense-hover` | `perf typing --terminals mock --scenario scale --expanded <all 11> --tick-ms 250 --screen dense-stream --pointer-over-pane --font-size 8 --width 1400 --height 800 --keys 300 --runs 1` | I `runs[repeat=0].values.link_row_scans_per_s` Count; I `counters.link_row_scans` Count; I `...ui_read_to_presented.p50` and `.p95`; I `...hops.ui_prepaint_start_to_paint_end.p50`; I `...ui_line_misses.p50` | typing checks, `env.scenario`, `values.grid_cols` between 200 and 240, `values.grid_rows` between 60 and 80, `values.pointer_over_pane`=1; opt-in (no gated metric) |
| `soak-scale` | `perf live --view focus --terminals mock --scenario scale --expanded <all 11> --tick-ms 250 --seconds 300 --flood-panes 1 --sample-secs 15` (timeout 420 s) | G (`os_optional`) `soak.slope_mib_per_min` MibPerMin; I `soak.raw_slope_mib_per_min`; I `soak.end_mib` Mib; I `live.cpu_percent_of_one_core` | `scenario`, `view`=focus, `tick_ms`=250, `reduced_motion`=false, `expanded_groups`=11, `soak.flood_panes`=1, `soak.samples_n` at least 17, `soak.flood_frames` at least 6000; `soak.memory_source` present (a string, `"unsupported"` allowed) |

Rail scroll (`perf rail-scroll`, no panes): after `RailView::when_loaded` and a 700 ms settle, step the rail's `ScrollHandle` (`RailView::scroll_handle().set_offset(point(0, -y))`, the same offset a wheel sets) by 32 px per frame from the top to the bottom (`max_offset`) and back, one step per `window.on_next_frame`, timing each synchronous `window.draw(cx).clear(cx)` and the group renders (`counters::group_renders`) per draw; at most 400 steps. Fields: `draw` and `frame_deltas` as in the drag report shape (`stats_json`), `group_renders_per_frame.mean`/`.max`, `reached_bottom`, plus `groups`, `expanded_groups`, `lanes_shown`, `tick_ms`, `scenario`, `view`.

Resize (`perf resize`): open `--load-panes` (mock load running, above), then cycle the window through `[(1100,700), (900,600), (1500,900), (1280,800), (1000,650)]` for `--steps` steps starting from the default 1280×800. Per step: stamp, `window.resize(size(px(w), px(h)))`, wait for the bounds change (the oneshot the screenshot path uses, `screenshot.rs` ~382), then time one `window.draw(cx).clear(cx)` (`step_draw`); `step_total` = stamp to the end of that draw. `resize.reflow_requests` = `MockCall::Resize` entries on the shown lane. Fields `resize.steps`, `resize.step_draw`, `resize.step_total` (`stats_json`), `resize.reflow_requests`, `load_panes`.

### Gating rule (stable-only)

New mock suites enter the gate only when stable.

1. The full re-baseline of [01-baseline-ab.md](01-baseline-ab.md) (after all code stages) records every new default suite with 10 runs; `--only <suite> --runs 10` (`pwsh scripts/perf.ps1 --update-baselines --only <suite> --runs 10`; a partial update keeps the file's fingerprint) re-seeds a single suite later. `soak-scale` is seeded with `--runs 5 --warmup 0` (about 25 minutes; the default 1 + 10 would be an hour).
2. New code in `keitora-perf` (`report.rs`, `main.rs` rows JSON): `Row` gains `spread_pct = (max - min) / median * 100` over the per-run values, shown as a column and written in the summary JSON. `--update-baselines` prints every gated metric whose spread exceeds 10% as "make info".
3. A metric over 10% is changed from `m(...)` to `info(...)` in the suite table, with a one-line comment naming the measured spread (no task or plan ids). A suite left with no gated metric moves out of the default set: new `Suite.opt_in: bool`, filtered out of `mock_suites()` but selectable with `--only`. `soak-scale` is `opt_in: true` from the start (a 5-minute suite times 6 rounds would add 30 minutes to the default run), and so is `focus-typing-dense-hover` (all its metrics are `info`); the other suites run by default.
4. Fallback for the switch suites: `to_painted` is quantised by the frame callback, so if `switch.to_painted.p50_ms` of `focus-switch-warm` or `focus-switch-cold` spreads over 10%, gate `switch.to_presented.p50_ms` (the Present return, the same unquantised hop the typing suites gate) in its place and make `to_painted` info; if both spread over 10% the suite follows rule 3.
5. Gated at 10% regression like every mock suite.

## Decisions that apply

- New mock suites enter the gate only when stable (rule above).
- `scale` is the world for the new typing and switch suites; `large` stays as is and its output is unchanged.
- Never measure on the real home; mock suites use the Demo world only.
- Cross-platform hard rule applies to any new metric ([06-platform-and-scripts.md](06-platform-and-scripts.md)); every new metric here is cross-platform (stamps, frame callbacks, the `ProcessProbe` memory of [04](04-counters-and-tracing.md), cross-platform with a recorded `memory_source`; an `Unsupported` reading is `null` and shown as `n/a`); Windows-only metrics never enter the gate.
- Scope is framework + baselines only; no fixes ([00-index.md](00-index.md)).

## Acceptance criteria

- `scale` (62 worktrees) and `scale-2x` (124) exist with the exact counts above, names `proj-NN`; `large()` output is unchanged; the scenario tests pass.
- No literal 12 remains in `suites.rs` or its tests; expected group and lane counts come from `keitora_demo::scenario::shape`.
- All nine suites (`focus-switch-warm`, `focus-switch-cold`, `focus-typing-scale`, `focus-typing-dense`, `focus-typing-dense-stream`, `focus-typing-dense-hover`, `rail-scroll-scale`, `focus-resize`, `soak-scale`) run on the mock backend, write reports and pass their checks.
- `switch.to_painted.p50_ms`, `ui_prepaint_start_to_paint_end` (paint_us) and `rows_rebuilt_per_key` are emitted; the click-to-first-painted stamp pair exists (`SwitchProbe`).
- `--pointer-over-pane` parks the pointer over the typed pane, and `focus-typing-dense-hover` reports `values.link_row_scans_per_s` and `counters.link_row_scans` (nonzero with the flag, zero without it, which a unit test of the harness's flag handling pins where it can without a window).
- `--load-panes 1..=3` works with `--terminals mock` on `perf typing` and `perf resize`; the cli tests are updated accordingly.
- Each suite's metrics are seeded with 10 runs (soak: 5); any metric over 10% spread is `info`, and the spread is visible in the run summary.
- Unit tests cover: `tui_frame` determinism and size, the soak slope formula (a known line gives its slope; a constant gives 0; a `null` sample gives a `null` slope), the switch lane selection (warm 4 / cold 8, `cold_opens` expectations), the new suite table rows (names and metric paths unique, checks present).
- Suites build and run on Windows, macOS and Linux (numbers for macOS/Linux owed); the new harness code is type-checked for macOS and Linux with the feature sets in [06-platform-and-scripts.md](06-platform-and-scripts.md) (`keitora-harness/perf,keitora-harness/screenshot` and `keitora-harness/perf,keitora-harness/tracy`).

## Out of scope

- Fixes for anything the suites reveal (see [07-improvement-map-and-results.md](07-improvement-map-and-results.md)).
- Real-backend variants of these suites ([03-scale-home.md](03-scale-home.md)).
- Load profiles and `--load` ([05-load-track.md](05-load-track.md)).
- Photon-level latency measurement and CI gating.
- README wording for the new suites ([06-platform-and-scripts.md](06-platform-and-scripts.md)).
