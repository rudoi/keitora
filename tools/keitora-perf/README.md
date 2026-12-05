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

Run it from the repo root, under pwsh on Windows, macOS or Linux. The script refuses to
start while a `keitora-harness` process is running (Windows can't replace a running exe, and
elsewhere a stray instance skews the numbers; a running Keitora, `keitora-app`, is fine). It
then makes one build with cargo's default job count,
`cargo build --release -p keitora-harness -p keitora-perf -p keitora-loadgen --features keitora-harness/perf`
(plus `-p keitora-test-home` with `--churn` and `-p keitora-fake-agents` with `--load`; this replaces any `perf,screenshot` build in `target/release`), and runs
`target/release/keitora-perf` (`.exe` on Windows only) with your arguments. Every run opens a shown window that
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
| `focus-typing-dense`, `focus-typing-dense-stream` | `perf typing --terminals mock`, `scale`, `--screen dense\|dense-stream --font-size 8 --width 1400 --height 800`, 300 keys | the UI hop to `Present` p50, the pane's paint (`ui_prepaint_start_to_paint_end`) p50, grid rows rebuilt per key (the stream's UI hop reported only) |
| `rail-scroll-scale` | `perf rail-scroll --view rail`, `scale`, all 11 groups open, no ticks | group renders per frame while the rail scrolls 32 px a frame to the bottom and back (draw p50 reported) |

**Opt-in suites** (`opt_in`) are not in the default set; `--only <suite>` runs them:

| Suite | App run | Metrics |
|---|---|---|
| `focus-switch-warm`, `focus-switch-cold` | `perf switch --view focus --terminals mock`, `scale`, all 11 groups open, ticks every 250 ms, `--mode warm\|cold --switches 40` | reported only: click → the target pane's first paint p50 and p95, click → `Present` |
| `focus-typing-scale` | `perf typing --terminals mock`, `scale`, `--load-panes 3`, 300 keys | reported only: the UI hop to `Present` p50, with three hidden panes redrawing like TUIs |
| `focus-resize` | `perf resize --view focus --terminals mock`, `scale`, `--load-panes 3 --steps 30` | reported only: each resize's draw p50, resize to drawn |
| `focus-typing-dense-hover` | `focus-typing-dense-stream` with `--pointer-over-pane` | reported only: link rows rescanned per second under the parked pointer (`values.link_row_scans_per_s`, `counters.link_row_scans`), the UI hop, the paint |
| `soak-scale` | `perf live --view focus --terminals mock`, `scale`, all 11 groups open, `--seconds 300 --flood-panes 1 --sample-secs 15` (its own 420 s timeout) | reported only: the memory slope in MiB per minute, from the first minute on, with the mock's retained bytes subtracted (`null`, shown `n/a`, where memory can't be read); the raw slope, the end memory and CPU reported |

The scale suites run on `scale`: 11 projects of 4 to 7 worktrees (62 lanes). They enter the
gate only when stable: after seeding, a gated metric whose runs spread more than 10% is
made `info` in `suites.rs`, and a suite left with no gated metric becomes opt-in.

The harness flags they use, on the mock terminals only:
- `perf typing --load-panes N` (1 to 3) opens hidden panes on other lanes and redraws them 30
  times a second on the alternate screen, about half their rows each frame. On
  `--terminals isolated-patched` the same flag runs a bounded loop in real panes instead.
- `perf typing --screen dense` fills the typed pane below its prompt rows with coloured
  words; `--screen dense-stream` also repaints its bottom six rows 30 times a second while
  keys echo. `--pointer-over-pane` (with either) parks the pointer over the fill before the
  first key, so every output frame rereads the link under it; without it no pointer is
  over the pane.
- `perf switch --mode warm|cold --switches N`, `perf rail-scroll`, `perf resize --steps N
  [--load-panes N]`, and `perf live --flood-panes N --sample-secs S` (the soak).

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
  and `stdin_to_echo_frame.p50`. The default binary is the pinned sidecar build,
  `target/keitora-herdr/<build id>/sidecar/herdr/keitora-herdr.exe` (build it with
  `python scripts/herdr-fork-build.py`). The app's guards start it in its own Job and check
  the teardown and both live servers (a stock herdr and the app's managed one; either may be
  absent). The
  suite is never in the default set, and with `--update-baselines`, `--only` must name it
  alone.
- **The live smoke** is an app run, not a suite (it has no gated metric):
  `target/release/keitora-harness.exe smoke --terminals isolated-patched --perf-out <tmp>\smoke.json`.
  It passes when `steps_ok`, `clean` and `live_accounting.untouched` are all true.

**Before and after every live run:**
- The machine is quiet: no `cl.exe`, `link.exe` or `UnrealBuildTool` (or the platform's
  compiler and build processes) in the tasklist, at least
  10 GB of free RAM, and no `keitora-harness` running. A running Keitora is fine.
- On Windows: run `pwsh scripts/live-snapshot.ps1 -Out <tmp>\before.json` before, the same with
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
  MiB 1, CPU 1 point, renders/s 5, MiB/min 0.5, counts 0.5). Group render rates are lower-is-better: pulses
  shouldn't re-render groups, and the live suites' checks (ticks, motion, open groups)
  catch a run that stopped moving.
- **Confirmation:** a regressed suite is re-run N more times and judged on all 2N runs.
  Only a regression that survives exits 1 (`--no-confirm` skips this).
- **Spread:** the table's `spread` column (and `spread_pct` in `summary.json`) is
  `(max - min) / median` of a metric's runs, in percent. `--update-baselines` prints a
  `make info` line for every gated metric whose spread is over 10%: too noisy to gate.
- **Opt-in suites:** a suite marked `opt_in` (a long soak, or one with no gated metric)
  is left out of the default run and of the fingerprint's "every suite"; `--only` runs it.
- **Broken, not slow:** a run that exits non-zero, times out (180 s, `--timeout`, or the
  suite's own timeout; killed by its own handle), writes no report, fails one of its suite's checks, or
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

## Platforms

The suites build on Windows, macOS and Linux (`scripts/cross-check.ps1` type-checks both from
Windows, also with the perf features). Baseline numbers exist for Windows only; macOS and Linux
numbers are owed until someone runs the suites there. Metrics only one OS can measure are
reported as unsupported elsewhere and are never gated. `scripts/live-snapshot.ps1` is
Windows-only (it reads `Win32_Process` through CIM): on macOS and Linux there is no
before/after snapshot, and the app's own live-server guard is the only check that a run left
the live herdr untouched.

## Scale Test home

`keitora-test-home create --world scale D:/scratch/scale-home` builds a live-shaped Test home: 11 projects
(`proj-01` to `proj-11`), 62 real git worktrees, 12 of them with a wide synthetic tree of empty
directories, a mix of absent, matching and branch-mismatched `WORKFLOW_STATE.json` files (16 / 31 / 15)
and a task store per project. The root is the `DIR` argument or `KEITORA_SCALE_HOME_DIR`; it never
defaults under the temp folder, and `create` refuses unless the volume holding it has 2 GiB free.
`keitora-test-home churn [--per-sec N] [--seconds S] DIR` then writes hook and task changes into its task
stores at a fixed rate (default 4 a second for 60 seconds); `reset DIR` deletes the home.

### `--live scale-home` (opt-in, a person's go-ahead only)

`--live scale-home` runs the app on the scale Test home, on the home's **own** keitora-herdr
server. It starts a real server, so it is never run without the go-ahead of the person whose
machine it is, and an agent never passes `--allow-unguarded-live` itself.

```
pwsh scripts/perf.ps1 --live scale-home --scale-home D:/scratch/scale-home
pwsh scripts/perf.ps1 --live scale-home --scale-home D:/scratch/scale-home --churn 4
pwsh scripts/perf.ps1 --live scale-home --scale-home D:/scratch/scale-home --only scale-home-resume
```

- `--scale-home DIR` (default `KEITORA_SCALE_HOME_DIR`) is required. The home must pass the
  Test home's rails and its registry must hold exactly `proj-01` to `proj-11`; otherwise the run
  stops (exit 2) and says to build it with `keitora-test-home create --world scale <DIR>`.
- The server is `--herdr-patched-bin`, else (on every OS) the pinned sidecar build
  (`target/keitora-herdr/<build id>/sidecar/herdr/keitora-herdr[.exe]`, on Windows with its
  `conpty\` set beside it). A missing file is exit 2, naming the path tried; a missing default
  says to run `python scripts/herdr-fork-build.py`.
- `--churn N` (1 to 50) runs `keitora-test-home churn --per-sec N --seconds <timeout> DIR` beside
  every app run and kills it by its own handle when the run ends. A churned run is never a
  baseline: `--churn` with `--update-baselines` is refused.
- `--allow-unguarded-live`: on macOS and Linux, where no live snapshot brackets the run, the run
  is refused without it. It does nothing on Windows.
- One `--live` per invocation. The scale-home flags are refused without `--live scale-home`.

**Guards.** On Windows the runner refuses unless `KEITORA_PERF_BRACKETED=1`, which only
`scripts/perf.ps1` sets, inside its bracket: it takes `live-snapshot.ps1 -Out` before (a failed
snapshot, or one with no live herdr server, stops the run), runs `keitora-perf`, then in a
`finally` takes the after snapshot and runs `-Compare`. A dirty compare fails the invocation
(exit 1) even when the suites passed; a `keitora-perf` failure keeps its own code. Runs without
`--live` are never bracketed.

**Environment.** Every app run (and the churn) starts from a cleared environment: the Test
home's own launch environment plus `KEITORA_SERVER_LIFE=kill-on-close`, and nothing else; no
`HERDR_*` and no `XDG_*` ever passes. The arguments are the suite's, then `--home <root>`,
`--herdr-patched-bin <bin>` and `--perf-out <file>`. The home's root is scrubbed from the logs
and the summary like the out folder.

| Suite | Runs | Gated | Reported |
|---|---|---|---|
| `startup-scale-home-rail`, `startup-scale-home-focus` | `perf startup --view rail\|focus`, all 11 groups open, on the home | first frame, loaded, memory after load | every startup phase, the status publisher open, directory reads and discovery walks |
| `live-scale-home-rail` | `perf live --view rail`, all 11 groups open, 10 s, no ticker (the home's own world) | memory after the run | CPU, group renders/s, herdr spawns, SQLite opens, TOML parses, directory reads, discovery walks, events per subscriber, worker queue wait p50 and p95 |
| `session-start-scale-home` | `perf session-start --launches 5`: five fake-agent launches on one lane, each to its first painted frame and back | warm launch total p50 | the cold launch, each stage's p50, herdr calls per launch |
| `scale-home-resume` (opt-in, `--only`) | `perf resume --phase seed --sessions 12` first (not timed), then `perf resume --phase boot --sessions 12` | nothing yet | all resumed, per-lane p50 and p95, how long a user launch was refused, the headroom wait, herdr spawns, worker queue wait p95 |

Every scale-home run checks that it ran on the home (`scenario: home`), and the session runs that
the home's server stopped with no process left and an empty Job. The resume run also checks that
12 lanes started, that the resumes alternated start and done, and that none failed or stayed
suspended. With `--update-baselines`, `--only` must name live suites alone (the four above);
`scale-home-resume` has no baseline.

The two harness runs behind them can also run on their own, on a home:

- `keitora-harness perf session-start --home DIR [--launches N] [--lane P/W]
  [--herdr-patched-bin PATH] --perf-out FILE` launches the fake agent N times (1 to 10, default
  5) and reports the stages between `session_launch`, `host_create`, `run_agent`, `wait_seen`,
  `bind_as`, `pipe_open`, `first_snapshot` and `first_painted`, the first launch cold and the
  rest warm.
- `keitora-harness perf resume --phase seed|boot --home DIR [--sessions N] ...` seeds N live
  sessions (1 to 24, default 12) on the first free lanes in rail order and closes, or boots on
  them and measures the recovery, probing a user launch on a spare lane until it is admitted.

`perf startup` and `perf live` also take `--home DIR` (without `--scenario` or `--tick-ms`: a
home has its own world and no ticker); a run on a home makes no update check and reports
`tick_cost: null`.

## Loaded runs (`--load`, a quiet machine only)

`--load <PROFILE> --confirm-quiet` measures typing tail latency while the machine is busy. It
runs the **loaded suites** instead of the default set, and keeps `keitora-loadgen` (built beside
the harness) running beside every run:

```powershell
pwsh scripts/perf.ps1 --load cpu:2xcores --confirm-quiet --out D:/scratch/loaded-cpu
pwsh scripts/perf.ps1 --load io --confirm-quiet --load-scratch D:/scratch/loadgen --out D:/scratch/loaded-io
pwsh scripts/perf.ps1 --load cpu:2xcores --confirm-quiet --live isolated-patched --out D:/scratch/loaded-iso
pwsh scripts/perf.ps1 --load cpu:4 --list   # the loaded suites, without running anything
```

| Profile | Load |
|---|---|
| `cpu:<N\|cores\|2xcores>` | N busy threads at normal priority (`cores` is the logical CPU count); at most 4 x the logical CPUs |
| `churn:<R>` | R process spawns a second (50 to 200), each the loadgen's own binary spinning 20 ms; at most 64 alive |
| `mem:<G>` | G GiB (a decimal, at most 32) held resident, a random sixteenth re-touched every second |
| `io` | two writers of synced 1 MiB blocks rolling 64 files of 4 MiB in `--load-scratch` |
| `mixed` | `cpu:<cores/2>` + `churn:50` + `mem:1` + `io` (needs `--load-scratch`) |

One profile per invocation (another profile is another invocation with its own `--out`).
Per run, keitora-perf starts the loadgen with `--seconds <timeout + 30>`, waits up to 30 s for
its ready line, runs the app with `--load-label <canonical profile>` (`cores` spelled out, as
`cpu:16`), then closes the loadgen's input, waits up to 10 s and kills it by its own handle, on
every path. A loadgen that refuses (exit 3) or never gets ready is a broken run. Its stderr is
in `<suite>/<tag>.loadgen.log`; `summary.json` gains `"load": {"profile", "loadgen_exit"}`.
`--load` is refused with `--update-baselines`, with `--timeout` above 870, without
`--confirm-quiet` (`--list` excepted) and with `--live scale-home`; `--loadgen PATH` picks
another loadgen, and `--load-scratch DIR` (required for `io` and `mixed`) must be an empty
folder made for it (the loadgen leaves only its `keitora-loadgen.marker` there).

The loadgen is contained and refuses unsafe settings on its own: `--seconds` is a hard cap
(1 to 900); with under 10 GiB of RAM available, or a `mem:<G>` leaving under
6 GiB, it exits 3 before any load starts, and a growing `mem` stops before the available RAM
drops under 4 GiB. On Windows it runs in a Job object that kills every child with it; on macOS
and Linux in its own process group, killing and waiting every child on every exit path, and on
Linux its children get a parent-death signal. If containment can't be set up it exits 4 and
runs nothing.

**Report-only suites and budgets.** `focus-typing-mock-loaded` and `focus-typing-scale-loaded`
are the same app runs as `focus-typing-mock` and `focus-typing-scale`;
`focus-typing-isolated-redraw-loaded` (only with `--live isolated-patched`) types 500 keys x 3
runs on a private keitora-herdr server into the fake agent's **redraw mode**
(`perf typing --pane-agent fake-redraw`: `KEITORA_FAKE_AGENT_MODE=redraw` redraws a four-row
frame in place on every key, as a full-screen agent UI does, launched from a throwaway Test
home). They run 1 warm-up + 3 runs by default and report, for `t0_to_painted` and
`ui_read_to_presented` (and `stdin_to_echo_frame` on the isolated one), p50, p95, p99, max and
the hitch counts `over_16_7`, `over_33` and `over_100` (samples strictly above 16.7, 33 and
100 ms), plus the flagged repeats, page faults, pane wakes and the visible pump's p95. Every
metric is `info`: they are never gated by the 10% rule and never written to `baselines.json`,
and the machine check is skipped. The two UI hops carry absolute budgets, `p99 <= 50 ms` and
`max <= 150 ms` (estimates for `cpu:2xcores`; shown for every profile): the verdict column says
`report`, or `OVER BUDGET` when the median misses its budget (`budget_met` in `summary.json`).
A missed budget never changes the exit code; only a broken run does.

**The quiet-window rule.** The load generator never runs beside real work. A loaded run is a
quiet-machine run: no agents working, no builds, no games. Only a person who has checked the
machine passes `--confirm-quiet`, never "to try it"; the isolated redraw suite also needs the
isolated-run go-ahead. A run on Windows with `--live` is bracketed by `live-snapshot.ps1` like
every other live run.

## Profiling companions

The counters and the suites say how much; a profiler says where. These are optional tools that sit
beside the suites; none of them runs in CI.

### Tracy zones

An opt-in build opens a zone at each step of the key-to-screen path:

```
ZTRACING=1 cargo build --release -p keitora-harness --features perf,tracy
```

`ZTRACING=1` must be set when the build runs: without it the tracing crate compiles stub spans
and the profiler sees nothing. Connect the Tracy profiler GUI of the matching generation
(Tracy 0.11.x). The client starts in on-demand mode, so nothing is recorded until the GUI
connects. Without the `tracy` feature the zones compile to nothing, and a `perf` build is
unchanged.

| Zone | Where | Covers |
|---|---|---|
| `keitora.key_down` | `on_key_down`, focus pane | the key event handler |
| `keitora.send_input` | `send_input`, focus pane | routing the bytes into the stream's input queue |
| `keitora.stream_write` | `write_input`, `keitora-stream` | the writer thread putting input on the link |
| `keitora.service` | `service`, focus pane | one pane wake: source events, then one pump |
| `keitora.stream_pump` | `Stream::pump`, `keitora-stream` | applying queued bytes to the terminal model |
| `keitora.prepaint` | `prepaint`, terminal element | shaping the visible rows |
| `keitora.paint` | `paint`, terminal element | drawing quads and glyphs into the scene |
| `keitora.present` | the eager present's kick, `present.rs` | the present request that follows output |

Seven zones exist off Windows: the eager present is a Windows mechanism, so on macOS and Linux
the frame ends at `keitora.paint`.

Pacer vblank re-arms are intentionally not counted: that needs a patch to GPUI.

### Per OS

- **Windows**: PresentMon records present times and the display latency of the window.
- **macOS**: Instruments with the Points of Interest (`os_signpost`) track. Keitora emits no
  signposts, so correlate the Instruments timeline with Tracy by time.
- **Linux**: `perf record -g -p <pid>` for CPU samples. On Wayland, the compositor's
  presentation timestamps give the present side.

Photon-level measurement (Typometer, a high-speed camera pointed at the screen) is a manual
method only; nothing in the suites automates it.
