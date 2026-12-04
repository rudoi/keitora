# 0088 — GPUI perf regression harness

Task #88, branch `llm/andrew/keitora/0088-gpui-perf-harness`, local trunk `gpui-poc`.
Parent plan: `plans/gpui-poc-completion.md` (Phase P; planning review P8 is binding:
**any baseline more than 10% worse fails the harness**).

## Goal

One local command, run from the repo root, that:

1. builds `keitora-gpui` in release with the `perf` feature (`-j 4`);
2. runs every **mock-backed** perf baseline N times (rail startup and live, focus-shell
   startup and live, board, rail drag, the focus view's pane metrics from the mock
   smoke, and the UI keystroke hop on the mock terminal source);
3. writes scrubbed per-run results plus a summary of medians;
4. compares the medians against committed baselines in **one** file,
   `gpui/results/baselines.json`;
5. prints a readable table and exits non-zero when any metric is more than 10% worse.

It also has an `--update-baselines` mode, opt-in live-herdr typing runs through the
existing guarded paths, and the owed doc on collecting Keitora's
`KEITORA_LATENCY_PROBE` numbers (for the user to run; never run by an agent).

The later perf tasks (UI keystroke latency, whole-app render budget) measure every
change with it.

## Scope

**In**
- A new workspace crate `gpui/perf` (`keitora-gpui-perf`, binary `gpui-perf`): suite
  table, runner, metric extraction, medians, gate, table, baselines read/write.
- `scripts/gpui-perf.ps1`: the one command (`cargo run --release -j 4 -p
  keitora-gpui-perf -- @args`).
- `--drag-perf` gains `--perf-out` (a JSON report next to its stdout text), so the
  harness never parses prose.
- `gpui/results/baselines.json`, seeded from the committed results (provenance kept
  per metric) and reconciled against a first full harness run on trunk HEAD.
- Docs: `gpui/perf/README.md` (usage, suites, baselines policy, safety) and
  `plans/0088-gpui-perf-harness/latency-probe.md` (the owed user procedure).
- Unit tests for median, path lookup, gate/threshold, table, baselines update, CLI
  parsing, scrubbing of the written summary.

**Out**
- CI wiring (Phase CI owns that; perf on shared runners is noise anyway).
- New measurements inside the app beyond the drag JSON. Typing hop breakdowns, present
  timing and idle CPU without pulses as a first-class run belong to the keystroke
  latency and whole-app render tasks; they add suites to this table.
- Running live-herdr suites by default, or at all from an agent in this workflow.
- Collecting the `KEITORA_LATENCY_PROBE` numbers (owed to the user).
- macOS/Linux runs (the harness is written portably, but only Windows is exercised).

## Architecture

```
scripts/gpui-perf.ps1 ──► cargo run --release -p keitora-gpui-perf -- <args>
                               │
gpui-perf (bin)                ▼
  cli      parse flags ─► Plan { suites, runs, out, mode, live }
  build    cargo build --release -j 4 -p keitora-gpui --features perf
  suites   static table: name, app args, metrics (path, unit, floor), opt-in?
  runner   for suite, for run in 1..=N: spawn target/release/keitora-gpui(.exe)
           <args> --perf-out <out>/<suite>/run-<i>.json; check exit + ok flags
  extract  metric path ("tick_cost.draw.p50_ms", "runs[repeat=0].hops.…p50") → f64
  stats    median per metric over runs
  gate     compare median vs baseline: Pass / Regressed / Improved / New / Missing
  report   table to stdout; <out>/summary.json (scrubbed via keitora-terminal's
           Scrubber); baselines.json rewritten only with --update-baselines
```

The suite table lives in code (one source of truth for args, metric paths, units and
floors). `baselines.json` holds only values and provenance, so a new metric is a code
change plus `--update-baselines --only <suite>`.

## Technical design

### Suites (default set, all `--terminals mock` or no terminals)

| Suite | App args | Metrics (median over runs) | Historical source |
|---|---|---|---|
| `rail-startup-normal` | `--startup-perf --view rail --scenario normal` | `startup.first_frame_ms`, `startup.loaded_ms`, `memory_after_load.private_working_set_mib` | `perf-rail.json` startup.normal |
| `rail-startup-large` | same, `--scenario large` | same | `perf-rail.json` startup.large |
| `focus-startup-large` | `--startup-perf --view focus --scenario large` | same | `perf-shell-rail.json` startup (focus) |
| `rail-live-large` | `--live-perf --view rail --scenario large --expanded <all 12> --tick-ms 250 --seconds 10` | `live.cpu_percent_of_one_core`, `live.group_renders_per_s`, `tick_cost.apply.p50_ms`, `tick_cost.draw.p50_ms`, `tick_cost.draw.p95_ms`, `memory_after_live.private_working_set_mib` | `perf-rail.json` live.large-all-t250-pulse |
| `rail-idle-reduced` | `--live-perf --view rail --scenario large --expanded <all> --tick-ms 0 --reduced-motion --seconds 10` | `live.cpu_percent_of_one_core` (idle, no pulses: the P8 idle budget) | `perf-rail.json` live.large-all-t0-reduced |
| `focus-live-large` | `--live-perf --view focus --scenario large --expanded <all> --tick-ms 250 --seconds 10` | as `rail-live-large` | `perf-shell-rail.json` live.large-all-t250-pulse.after |
| `board` | `--board-perf --view board --scenario large` | `startup.first_frame_ms`, `memory_after_settle.private_working_set_mib`, `redraw_breakdown.{roots_only,one_row,open_lane,whole_window}.p50_ms`, `tasks_changed.draw.p50_ms`, `drag.per_move.draw.p50_ms`, `drag.per_move_board_notifies_only.retarget_and_draw.p50_ms`, `dispatch_menu.open_and_draw.p50_ms`, `tag_filter.key_and_draw.p50_ms` | `perf-board.json` summary |
| `rail-drag` | `--drag-perf --view rail --scenario large` | `frame_deltas.p50_ms`, `frame_deltas.p95_ms`, `draw.p50_ms`, `draw.p95_ms` | `gpui/FRICTION.md` (drag, release) |
| `focus-typing-mock` | `--perf typing --terminals mock --keys 300 --runs 1` | `runs[repeat=0].hops.frame_read_to_painted.{p50,p95}`, `…t0_to_painted.p50` | none (new) |
| `focus-smoke-mock` | `--smoke --terminals mock` | `lanes[lane=1].select_search.select_copy.move_to_paint_ms.{p50,p95}`, `…search.older.first_paint_ms`, `…search.older.jump_to_highlight_ms` | none (new) |

A run **fails the harness** (exit 2, distinct from a regression's exit 1) if the app
exits non-zero, writes no report, or reports itself broken (the smoke's `steps_ok`/
`clean` false; a typing run with notes of flagged repeats is treated as failed when
`FAILED` set the exit code).

### Opt-in live suites (never default)

`--live isolated-patched --herdr-patched-bin <path>` adds `focus-typing-isolated-patched`
(`--perf typing --terminals isolated-patched --herdr-patched-bin <path> --keys 500
--runs 3`, one process, metrics from the pooled repeat 0). `--live scratch` adds
`focus-typing-scratch` (Scratch panes on the live server, the owned-pane guards). Both
go through the app's existing guarded paths: the harness only passes flags; the private
server's teardown checks and the owned-pane allowlist are the app's. Baselines:
`perf-focus-typing-patched-after.json` and `perf-focus-typing-stock.json`. The harness
refuses `--live` together with `--update-baselines` unless `--only` names the live suite
(so a live run can never silently rewrite mock entries), and prints a one-line warning
before starting.

### Metric paths

Dot-separated keys; an array segment `name[k=v]` picks the first element whose field
`k` equals `v` (number or string). Missing paths are a `Missing` verdict, not a panic.

### Gate

For each metric: `better = lower` for every current metric (times, memory, CPU,
render rates). `delta = median - baseline`; **Regressed** when
`delta > 0.10 × baseline` **and** `delta > floor` (the metric's absolute noise floor:
ms metrics 0.1 ms, startup ms 15 ms, MiB 1.0, CPU 1.0 point, renders/s 5).
**Improved** when it is better by the same test; **Pass** otherwise; **New** when there
is no baseline; **Missing** when the run didn't report it (treated as a harness failure).
The threshold is a constant `REGRESSION_PCT = 10.0` (P8); `--threshold` exists only for
local experiments and is printed in the table header when not 10.

### Output

- Table: `suite | metric | baseline | median | Δ% | verdict`, regressions first, then a
  one-line verdict. Plain ASCII so it pastes into a task note.
- `<out>/summary.json` (default `<out>` = `target/gpui-perf/latest`, gitignored):
  machine facts (logical CPUs, OS, git short sha, runs, threshold), per-suite per-run
  values, medians, verdicts. Written through `keitora_terminal::perf::scrub::Scrubber`
  (username, machine name, out dir). Per-run app JSONs land next to it.
- `--update-baselines` rewrites the measured entries in `gpui/results/baselines.json`
  with the medians and `source: "gpui-perf <sha>, median of N runs"`, keeps everything
  else, and still prints the table.

### `baselines.json`

```json
{
  "about": "...",
  "threshold_pct": 10,
  "suites": {
    "rail-live-large": {
      "tick_cost.draw.p50_ms": { "value": 0.545, "source": "perf-rail.json live.large-all-t250-pulse" }
    }
  }
}
```

Seeding policy: import every historical number that measured the same configuration.
Then run the full harness on trunk HEAD; where trunk is within ±10% of history the
historical value stays (continuity); where it differs by more, trunk's median replaces
it and the historical value is kept as `historical` with a note. New suites are seeded
from that run.

### Drag JSON

`--drag-perf --perf-out f.json` writes `{groups, refresh_interval_ms, frame_deltas:
{n, mean_ms, p50_ms, p95_ms, p99_ms, max_ms, over}, draw: {…}, drop_in_place_ms: [..],
drop_to_top_ms, order_saved}`; the stdout text stays as it is. The CLI check that
`--perf-out` goes with a perf run accepts `--drag-perf`.

## Dependencies

- Existing perf entry points in `gpui/app` (`--startup-perf`, `--live-perf`,
  `--board-perf`, `--drag-perf`, `--perf typing`, `--smoke`, `--perf-out`).
- `keitora-terminal`'s `perf::scrub` (reused, not copied).
- `serde_json` (already in the lock). No new third-party crates.

## Risks

- **Noise on a shared desktop** (games, other builds): medians of 5 plus absolute
  floors; the table tells the user to re-run on a quiet machine before trusting a
  failure. The harness never decides a regression is noise.
- **Historical numbers from older code or other conditions** (20 s live windows,
  interleaved sessions): handled by the seeding policy, with history kept in the file.
- **Run time**: ~6–8 minutes for N=5; `--runs`, `--only` shorten it.
- **Windows on the desktop**: perf runs open shown windows (by design, frames need a
  shown window). Mock only; nothing touches herdr unless `--live`.
- **Live suites**: only through the app's guarded paths; never default; never run in
  this workflow.

## Open questions (decided)

1. *PowerShell or Rust?* Rust bin + a two-line `.ps1` wrapper: the gate logic must be
   unit-tested under `cargo test --workspace`, and the scrubber already exists in Rust.
2. *Parse the drag run's text or give it JSON?* JSON (`--perf-out`); text parsing is
   brittle.
3. *Typing on the mock: how many keys?* 300 keys × 1 repeat per process; N processes
   give the median. The hop being measured (frame read → painted) is the UI's own.
4. *Where do results go?* `target/gpui-perf/latest` by default (never committed);
   `--out` to choose.

## Complexity

Medium (one new crate, a small app change, docs, a baseline file). Fracture,
Singletonize and Loss check are skipped; the stage notes stay light.

## Revisions (binding; from the automated fact check and adversarial review)

These override the sections above where they disagree.

1. **Unthrottled windows for every perf run.** The app turns GPUI's inactive-window
   throttle (about 30 fps) off for `--perf typing`/`--smoke` only. A harness run lasts
   minutes and the user keeps working, so the window loses focus. The throttle is now
   off for every perf run (`--startup-perf`, `--live-perf`, `--board-perf`,
   `--drag-perf`) too.
2. **Machine fingerprint.** `baselines.json` records `machine: { logical_cpus,
   refresh_interval_ms }`. A run on a different fingerprint refuses to gate (exit 2) and
   says to pass `--update-baselines` for a local baseline. The drag's `frame_deltas` are
   pinned to the refresh interval by construction, so they are reported, not gated.
3. **Baselines come from harness runs on trunk, not from history.** The committed
   results measured other configurations (an older `large` with 96 lanes, 20 s windows,
   different field names, no `loaded_ms` for the focus startup). Every gated value is
   seeded from a full harness run on `gpui-poc` HEAD. The historical number, where one
   measured the same thing, is kept as `historical` (information only). A table of
   metrics where trunk is more than 10% worse than history goes into the stage notes for
   the user to judge: the harness never decides that a historical loss was noise. On
   `improved` verdicts the harness prints a hint to re-run `--update-baselines`, so
   headroom from an improvement doesn't hide a later regression.
4. **Gate only what is stable; report the rest.** Every metric has `gated: bool`. The
   gate covers p50s, CPU, memory and startup. p95s, frame deltas and paint-quantized
   search jumps are reported with an `info` verdict. Floors: ms metrics 0.05 ms, startup
   15 ms, MiB 1.0, CPU 1.0 point, renders/s 5.
5. **Warm-up and confirmation.** Each suite runs one discarded warm-up run first
   (`--warmup`, default 1). Runs go round-robin across suites, so a burst of machine load
   spreads over suites instead of sinking one. A suite with a gated regression is re-run
   N more times and judged on the median of all 2N runs; only a regression that survives
   exits 1.
6. **Run validity is checked, not assumed.** Most perf runs exit 0 even when they did
   nothing useful. Each suite lists checks on its report:
   - typing: `runs[repeat=0].values.repeats_flagged == 0` and `repeats_pooled >= 1`
   - board: `tasks_changed.failed == 0`, `drag.error` absent,
     `tag_filter.keys_reached_the_field == true`, `dispatch_menu.opened >= 1`
   - drag: `order_saved == true` (a failed drag writes no report at all)
   - smoke: `steps_ok`, `clean`, `lanes[lane=1].select_search.ok`
   - configuration echoes: `scenario`, `view`, `tick_ms`, `reduced_motion`,
     `expanded_groups == 12` where the run reports them
   A failed check, a missing report, a timeout or a non-zero exit is a **broken run**
   (exit 2), never a regression. The harness removes `KEITORA_REDUCED_MOTION` from the
   child's environment. If the system setting forces reduced motion, the
   `reduced_motion` echo check fails and says why.
7. **Render rates are two-sided.** `group_renders_per_s` also drops when pulses break or
   ticks stop. It uses `Better::Steady`: a change past the threshold and the floor in
   either direction is a regression.
8. **Timeouts and exit codes.** Each run has a timeout (180 s by default; `--timeout`),
   after which the harness kills that child by its own handle (its PID, never by image
   name). Exit codes: 0 pass; 1 a confirmed regression; 2 a broken run, a machine
   mismatch or bad usage (the app's own usage error, exit 2, is reported as a harness
   misconfiguration).
9. **The script builds; the harness doesn't.** `scripts/gpui-perf.ps1` runs one
   `cargo build --release -j 4 -p keitora-gpui -p keitora-gpui-perf --features
   keitora-gpui/perf`, so there is one build, one feature resolution and no nested cargo
   lock. Then it runs `target/release/gpui-perf.exe` with the user's arguments and ends
   with `exit $LASTEXITCODE`. Before building, the script refuses to start when a
   `keitora-gpui` process is running (Windows can't overwrite a running exe), naming
   its PIDs. Note: this build replaces any `perf,screenshot` build in `target/release`.
10. **P8 budgets as a column.** Metrics that have a P8 budget show it, as information
    (the 10% gate is the failing rule). Those metrics are the UI keystroke hop (3 ms; on
    the mock this is the UI's own share), idle CPU with no pulses (1%), first frame
    (300 ms), and memory (60 MiB). The keystroke-latency task may run the opt-in
    `--live isolated-patched` suite: the ground rules allow patched herdr on isolated
    servers. This workflow only builds it. The whole-app render task adds suites (first
    terminal frame, memory with every surface) as rows in the same table.
11. **Scrubbing.** The summary and copied reports go through `Scrubber`, built twice:
    once with the out dir as the root, once with the repo root. That covers the
    username, the machine name and both paths, including a `--herdr-patched-bin` argv.
    Metric names are written from the suite table after scrubbing, so the scrubber
    can't mangle them. `source` strings in `baselines.json` are
    `gpui-perf <short sha>, median of N runs`: no OS, GPU or host details.
12. **Smoke metrics.** `search.*.first_paint_ms` can be null, so it isn't used. The
    smoke gates `select_copy.move_to_paint_ms.p50` and reports its p95 and
    `search.older.jump_to_highlight_ms` (which includes a 40 ms settle and is
    paint-quantized) as information.
13. **The proposal's claim was wrong:** flagged typing repeats do not set the app's
    failure exit. Revision 6's `repeats_flagged` check covers it.
