# keitora-perf: the perf regression harness

One command reruns every perf baseline of the app (`crates/keitora-app`, run through
`keitora-harness`) and fails when one
gets more than 10% worse than `tools/keitora-perf/baselines.json`.

```powershell
pwsh scripts/perf.ps1                     # every mock suite, 1 warm-up + 5 runs each (~12 min)
pwsh scripts/perf.ps1 --only 'board,rail-drag' --runs 3
pwsh scripts/perf.ps1 --list              # suites, their app flags and metrics
pwsh scripts/perf.ps1 --update-baselines  # after a deliberate change, or to lock in a win
```

Run it from the repo root. The script refuses to start while a `keitora-harness` process
is running, because Windows can't replace a running exe and a stray instance skews the
numbers (a running Keitora, `keitora-app`, is fine). It then makes one build,
`cargo build --release -j 4 -p keitora-harness -p keitora-perf --features keitora-harness/perf`
(this replaces any `perf,screenshot` build in `target/release`), and runs
`target/release/keitora-perf.exe` with your arguments. Every run opens a shown window that
closes itself. The windows aren't throttled when they lose focus, so you can keep
working, but a busy machine still adds noise.

**Exit codes:** `0` pass, `1` a confirmed regression, `2` a broken run, a machine
mismatch or bad usage. A failed build passes cargo's code through.

The runner starts the harness with its command line (`keitora-harness perf startup …`,
`keitora-harness smoke …`; `keitora-harness --help` lists them). `--app <exe>` runs the suites
against another build, which must speak the same command line: a build from before the
command line moved to subcommands (`--startup-perf` and the like) needs the runner of its
own time.

## What it runs

All default suites run on the Demo world and nothing touches herdr.

| Suite | App run | Gated metrics |
|---|---|---|
| `rail-startup-normal`, `rail-startup-large`, `focus-startup-large` | `perf startup` | first frame, loaded, private working set |
| `all-surfaces` | `perf startup --view focus --all-surfaces`, `large`: after the first frame, the board, Focus again and a toast, then a 1.5 s settle | private working set with every surface loaded (the board's first show is reported) |
| `rail-live-large`, `focus-live-large`, `grid-live-large` | `perf live`, `large`, all 12 groups open, ticks every 250 ms, 10 s | CPU, group renders/s (steady: a drop past the gate fails too, since it can mean the ticks stopped moving groups), tick apply and draw p50, memory |
| `rail-idle-reduced` | `perf live`, no ticks, `--reduced-motion` | idle CPU |
| `rail-idle-pulsing` | `perf live`, no ticks, motion on, all 12 groups open | group renders/s (CPU and presents/s are reported: the frame pacer runs at the display rate while pulses animate; presents/s must be at least 10, and group renders/s at most 1: the pulses animate in the scene) |
| `board` | `perf board`, `large` | first frame, memory, the redraw breakdown, tasks-changed draw, drag per move, menu, filter key |
| `diff` | `perf diff`, `large` (`proj-01/main`: 400 files, an 8 000-line highlighted file, a 20 000-line plain one) | open → first file painted p50 (8 opens), memory, select draw, page-scroll draw inline and side by side, mode toggle draw, whole-window redraw; a re-measure and a jump to the end reported only |
| `rail-drag` | `perf drag`, `large` | draw p50 (frame deltas follow the display's refresh rate, so they're reported, not gated) |
| `focus-typing-mock` | `perf typing --terminals mock`, 300 keys | the UI hop: frame read → painted p50, key → painted p50 |
| `focus-smoke-mock` | `smoke --terminals mock` | drag-select move → paint p50 |

p95s, frame deltas and search jumps are reported as `info` and never fail. Every
startup report (the startup suites and `board`) also carries `startup.phases`: the
process age at `main`, around the platform's creation, after GPUI's init, fonts, theme
and backend, at the window's opening, the first root render, loaded and the first
frame, in ms. They say where the startup time goes and are never compared. The first
frame is stamped two frames after the loaded view is drawn, the same rule for the rail,
focus and the board. P8 budgets
show in the `budget` column, as information. The budgets are: first frame 300 ms,
memory 60 MiB, idle CPU 1%, and the UI's 3 ms share of a keystroke. The 10% gate is
the rule that fails a run.

### Live runs (opt-in, isolated servers only)

The pane speaks only keitora-herdr's byte stream, so a stock live herdr server can't feed
it. Every real-terminal run therefore uses a **private server**, never the live one.
`--live scratch` was removed.

- **keitora-herdr:** `--live isolated-patched [--herdr-patched-bin path]` adds the
  `focus-typing-isolated-patched` suite. Its gated metrics are `ui_read_to_presented.p50`
  and `stdin_to_echo_frame.p50`. The default binary is
  `%LOCALAPPDATA%\keitora-gpui-poc\herdr-build\target-stream\release\keitora-herdr.exe`. The
  app's guards start it in its own Job and check the teardown and the live identity. The
  suite is never in the default set, and with `--update-baselines`, `--only` must name it
  alone.
- **The live smoke** is an app run, not a suite (it has no gated metric):
  `target/release/keitora-harness.exe smoke --terminals isolated-patched --perf-out <tmp>\smoke.json`.
  It passes when `steps_ok`, `clean` and `live_accounting.untouched` are all true.

**Before and after every live run:**
- The machine is quiet: no `cl.exe`, `link.exe` or `UnrealBuildTool` in the tasklist, at least
  10 GB of free RAM, and no `keitora-harness` running. A running Keitora is fine.
- Run `pwsh scripts/live-snapshot.ps1 -Out <tmp>\before.json` before, the same with
  `after.json` after, then `-Compare <tmp>\before.json <tmp>\after.json`. A non-zero exit fails
  the run. The script checks:
  - every `herdr.exe` by PID, start time and full path;
  - the Keitora home's own state (modified time and size of its top-level files, `herdr\`,
    `logs\` and each `<project>\shared\`); worktree checkouts are counted, not walked,
    and what the live Keitora and herdr write themselves (databases, logs, session
    snapshots) is listed, not failed;
  - `keitora.toml` for Test-home fixtures, if it changed;
  - with `-HerdrFolders`, herdr's own folders.

  It is read-only, and its output holds real paths, so keep it under `%TEMP%`.
- Keep the real `KEITORA_HOME`: the guards read it, read-only, to find the live server's markers.
  Set fresh temp `KEITORA_CONFIG_HOME` and `KEITORA_DATA_DIR` in the same command, and delete
  them afterwards.
- Stop unless the run reports the expected live server PID.

**Re-baseline** (in this order, one isolated server at a time, on a quiet machine):

| # | What | Command | Writes |
|---|---|---|---|
| R1 | keitora-herdr typing (gated) | `pwsh scripts/perf.ps1 --live isolated-patched --only focus-typing-isolated-patched --update-baselines --runs 10` | `tools/keitora-perf/baselines.json`, that suite only. It aborts on a machine whose CPUs or refresh rate differ from the file's |
| R4 | keitora-herdr typing (reference) | `target/release/keitora-harness.exe perf typing --terminals isolated-patched --keys 500 --runs 3 --perf-out <tmp>\typing.json` | `<tmp>\typing.json` (local, never committed) |
| R2 | the live smoke | as above | nothing |

Raw outputs of reference runs stay local; only what `baselines.json` takes from them is
committed.

## How it decides

- **Runs:** each suite has one discarded warm-up run, then N runs (default 5),
  round-robin across suites so a burst of machine load spreads out instead of sinking
  one suite. The metric is the **median** of its runs.
- **Gate:** a gated metric **regresses** when it is more than 10% worse than its
  baseline **and** worse by more than its unit's noise floor (ms 0.05, startup ms 15,
  MiB 1, CPU 1 point, renders/s 5). Group render rates are lower-is-better: pulses
  shouldn't re-render groups, and the live suites' checks (ticks, motion, open groups)
  catch a run that stopped moving.
- **Confirmation:** a regressed suite is re-run N more times and judged on all 2N runs.
  Only a regression that survives exits 1 (`--no-confirm` skips this).
- **Broken, not slow:** a run that exits non-zero, times out (180 s, `--timeout`;
  killed by its own handle), writes no report, fails one of its suite's checks, or
  lacks one of its gated metrics stops the harness with exit 2. The checks cover the
  echoed scenario, view, tick period, reduced motion and open groups, the board's
  failure flags, flagged typing repeats, the smoke's `steps_ok`/`clean`, and the drag's
  saved order and frame counts. On Windows every mock suite also checks
  `env.vsync == "demand"`: the report records the patched GPUI platform's patches and
  vsync mode (patches), so a stale build or `KEITORA_GPUI_VSYNC=always` is
  refused rather than measured. `KEITORA_REDUCED_MOTION` is
  removed from the app's environment. If Windows' "Show animations" setting is off, the
  pulse suites fail their reduced-motion check instead of measuring the wrong thing.
- **Machine:** `baselines.json` records the logical CPUs and the display's refresh
  interval. On a different machine the harness refuses to compare (exit 2); run
  `--update-baselines` for a local baseline (and don't commit it). The CPUs are always
  compared. A refresh interval GPUI couldn't report (the app then guesses 60 Hz and
  marks it `refresh_interval_estimated`) is never used: the check then compares the
  CPUs only and says so.
- **One fingerprint per file:** the machine is recorded once for every suite, so only
  an update of every suite replaces it. A partial update (`--only`) keeps the file's
  machine, and on a different machine it is refused rather than mixing two machines'
  values under one label.

## Results

`target/keitora-perf/latest/` (`--out` to change; the harness only clears a folder it
created) holds:
- `summary.json`: commit, machine, every run's values, medians and verdicts
- one folder per suite with each run's report and log

Everything is scrubbed of the username, the machine name and the repo root: the app
scrubs each run report as it writes it, and the harness scrubs the summary and the
run logs (of the out dir too), also when a run breaks.

## Baselines

`tools/keitora-perf/baselines.json` holds one `value` per suite and metric, with its
`source`, for example `keitora-perf <sha>, median of 5 runs`. Some entries also have a
`historical` value: an earlier recording of the same measurement from the committed
`perf-*.json` results, kept for reference only. To refresh the baselines:

1. On a quiet machine, run `pwsh scripts/perf.ps1 --update-baselines --runs 10`.
   Ten runs, not five: a baseline is used by every later run, so it needs a
   better-centred median. In the first seeding, a 5-run median of the board's filter
   key (runs spread 2.75 to 3.85 ms) came out low enough that an unchanged tree then
   failed the gate.
2. Commit the file with the change that moved the numbers, and say why in the
   message.
3. When the table says `improved`, lock the gain in the same way, so the headroom
   doesn't hide a later regression.

Suites, metric paths, units, floors, budgets and checks live in `tools/keitora-perf/src/suites.rs`.
To add a suite or metric, add a row there and seed it with
`--update-baselines --only <suite>`.

## CI

Perf gating is local only. Hosted runners have no GPU (DirectX falls back to WARP, a
software rasteriser), may not show windows at all, and don't match the machine in
`baselines.json`, so their numbers mean nothing. The `Release check` workflow
(`.github/workflows/release-check.yml`: Windows, on pushes to `main` and manual runs
only, never gating) makes the same release build as `scripts/perf.ps1`, turns the
runner's client-area animations on, and tries a smoke run:
`keitora-perf.exe --runs 1 --warmup 0 --no-confirm --update-baselines --baselines <temp file>`.
Recording into a throwaway file skips the comparison: the run only asks whether every
mock suite still runs, reports and passes its checks. It can also exit 2 when GPUI can't
report the display's refresh rate. A failure is a warning plus a job-summary line, and
the results are uploaded as the `keitora-perf-smoke` artifact.

The same smoke runs locally with `pwsh scripts/ci-local.ps1 -Only release-build -PerfSmoke`
(it writes only under `target/ci-local/`, never `tools/keitora-perf/baselines.json`).
