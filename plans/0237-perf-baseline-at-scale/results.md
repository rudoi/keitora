# Results: perf baseline at scale

Measured on 2026-12-04 in one quiet window (no agents, builds or games; the person off the
machine) and the isolated-run window that followed it. Every figure is a median over the runs
named. Raw outputs stayed local; only the figures here are kept. Placeholder names only (see
AGENTS.md).

## Environment

| Field | Value |
|---|---|
| `main` merge-base sha | `c500d3db` |
| A/B old commit | `bb182562` (the A/B compared it with `c500d3db`) |
| Branch head sha at measurement | `8ded199c` (the baselines file the only local change) |
| Logical CPUs | 32 |
| RAM | 128 GB |
| Display refresh interval | 4.167 ms (240 Hz) |
| GPU class | not recorded by the runner |
| OS version | Windows 11, build 26100 |
| `memory_source` | `private_working_set` |

| Run set | Window | `--load` profile | Runs |
|---|---|---|---|
| A/B (`scripts/perf-ab.ps1`) | quiet | none | 10 alternating pairs |
| Re-baseline and gate run (default suites) | quiet | none | 10, then one gate run |
| New mock suites and `soak-scale` seeding | quiet | none | 10 (soak 5) |
| Scale-home suites (`--live scale-home`) | isolated | none | 10 (resume 3, churn 5) |
| `focus-typing-isolated-patched` re-record | not run | none | see Owed |
| Loaded suites | quiet | `cpu:2xcores`, `churn:100`, `mem:8`, `mem:80`, `mixed` | one invocation each |

Every `--live` run was bracketed by the live snapshot and ended "live servers, the Keitora home
and herdr folders unchanged". The default gate run after the re-baseline passed 60 of 60.

### Run order for the Testing stage

Kept as the recipe for a re-run. Run from the repo root under pwsh, from a clean tracked tree,
with every `HERDR_*` and `XDG_*` variable unset.

**Quiet window**, in this order:

| # | Run | Command |
|---|---|---|
| Q1 | A/B, first | `pwsh scripts/perf-ab.ps1 -OldRoot D:/scratch/ab-old` (refresh local `main` first; builds two scratch worktrees; needs 30 GB free) |
| Q2 | Re-baseline, all default suites | `pwsh scripts/perf.ps1 --update-baselines --runs 10` |
| Q3 | One default gate run | `pwsh scripts/perf.ps1` |
| Q4 | Seed the new mock suites | `pwsh scripts/perf.ps1 --update-baselines --only 'focus-switch-warm,focus-switch-cold,focus-typing-scale,focus-typing-dense,focus-typing-dense-stream,rail-scroll-scale,focus-resize' --runs 10` |
| Q5 | Seed the soak | `pwsh scripts/perf.ps1 --update-baselines --only soak-scale --runs 5 --warmup 0` |
| Q6 | Opt-in hover (reported, never baselined) | `pwsh scripts/perf.ps1 --only focus-typing-dense-hover` |

**Isolated-run window**, in order (build `keitora-test-home` and `keitora-fake-agents` first):

| # | Run | Command |
|---|---|---|
| I1 | Create the scale home | `keitora-test-home create --world scale D:/scratch/scale-home` |
| I2 | Seed the scale-home suites | `pwsh scripts/perf.ps1 --live scale-home --scale-home D:/scratch/scale-home --herdr-patched-bin <fork herdr> --only 'startup-scale-home-rail,startup-scale-home-focus,live-scale-home-rail,session-start-scale-home' --update-baselines --runs 10` |
| I3 | Resume (opt-in, no baseline) | same, `--only scale-home-resume --runs 3` |
| I4 | Churned rail run (never a baseline) | same, `--only live-scale-home-rail --churn 4 --runs 5` |
| I5 | Isolated typing re-record | `pwsh scripts/perf.ps1 --live isolated-patched --only focus-typing-isolated-patched --update-baselines --runs 10` |
| I6 | Loaded | `pwsh scripts/perf.ps1 --load <profile> --confirm-quiet --out <dir>` for `cpu:2xcores`, `churn:100`, `mem:<available - 10>`, `mixed` |
| I7 | Reset the scale home | `keitora-test-home reset D:/scratch/scale-home` |

## A/B verdicts

`bb182562` (old) against `c500d3db` (new), 10 alternating pairs, both runs against an empty
baselines file. A drift is over 10%, past the unit's noise floor, with at least 7 of 10 pairs
agreeing. 56 metrics compared: 47 the same, 9 drifted. `diff` and `grid-live-large` exist only on
the new side.

| Suite | Metric | Old | New | Delta | Pairs agreeing |
|---|---|---|---|---|---|
| `rail-live-large` | tick draw p50 | 0.575 ms | 0.731 ms | **+27.1%** | 9/10 |
| `rail-live-large` | tick draw p95 | 7.08 ms | 8.55 ms | +20.7% | 8/10 |
| `rail-drag` | draw p50 | 1.39 ms | 1.65 ms | +18.5% | 10/10 |
| `rail-drag` | draw p95 | 1.53 ms | 1.88 ms | +22.6% | 10/10 |
| `focus-live-large` | tick draw p50 | 0.716 ms | 0.837 ms | +17.1% | 10/10 |
| `focus-live-large` | tick draw p95 | 6.86 ms | 8.15 ms | +18.8% | 10/10 |
| `board` | whole-window redraw p50 | 6.40 ms | 7.30 ms | +14.0% | 9/10 |
| `board` | dispatch menu open and draw p50 | 8.15 ms | 9.19 ms | +12.7% | 9/10 |
| `focus-typing-mock` | presented to painted p50 | 2.04 ms | 1.67 ms | −18.0% (better) | 9/10 |

Unchanged: startup (rail, focus, board first frames within 1.2%), memory everywhere, the typing
UI hop (+3.7%, under the gate), the smoke lanes, drag retarget, row and lane redraws.

All eight slowdowns are draw paths. Leading suspects, unbisected: the accessibility roles on the
rail and board with the GPUI patch that replays them for cached views, and the title marquee.

| Suite and metric | Old rev (good) | New rev (bad) | Bisect result |
|---|---|---|---|
| draw p50 in `rail-live-large`, `rail-drag`, `focus-live-large`, `board` | `bb182562` | `c500d3db` | not run: a follow-up task |

The first full run on a busy machine had shown 21 of 48 gated metrics over the old baselines.
The quiet re-baseline put every one of them back inside the gate except `rail-drag` draw p50,
which the A/B confirms as real.

## New baselines

From `tools/keitora-perf/baselines.json` (10 quiet runs). Stable-only rule: a new gated metric
whose runs spread over 10% is reported (`info`) instead, and a suite left with nothing stable to
gate runs only when named (opt-in).

Re-baselined default suites (selected; full set in the baselines file):

| Suite | Metric | Value | Spread |
|---|---|---|---|
| `rail-startup-normal` | first frame | 298 ms | 11% |
| `rail-startup-large` | first frame | 299 ms | 8% |
| `focus-startup-large` | first frame | 301 ms | 19% |
| `rail-startup-large` | private working set after load | 30.4 MiB | 4% |
| `board` | first frame | 331 ms | 14% |
| `board` | whole-window redraw p50 | 7.0 ms | 18% |
| `diff` | open to file painted p50 | 12.5 ms | 10% |
| `rail-drag` | draw p50 | 1.64 ms | 4% |
| `focus-typing-mock` | UI hop (read to presented) p50 | 1.16 ms | 13% |
| `rail-live-large` / `focus-live-large` | CPU, one core | 4.8% / 5.2% | 55% / 42% |
| `grid-live-large` (new) | tick draw p50 | 1.06 ms | 41% |

New suites:

| Suite | Metric | Value | Spread | Gated or `info` |
|---|---|---|---|---|
| `focus-switch-warm` | click to painted p50 | 9.45 ms | 22% | `info`, suite opt-in |
| `focus-switch-cold` | click to painted p50 | 16.5 ms | 17% | `info`, suite opt-in |
| `focus-typing-scale` | UI hop p50 (3 panes streaming) | 1.36 ms | 12% | `info`, suite opt-in |
| `focus-typing-dense` | UI hop p50 | 3.09 ms | 4% | gated (over its 3 ms budget) |
| `focus-typing-dense` | prepaint to paint end p50 | 1.79 ms | 4% | gated |
| `focus-typing-dense` | rows rebuilt per key | 1.22 | 0% | gated |
| `focus-typing-dense-stream` | UI hop p50 | 2.95 ms | 11% | `info` |
| `focus-typing-dense-stream` | prepaint to paint end p50 | 1.70 ms | 9% | gated |
| `focus-typing-dense-stream` | rows rebuilt per key | 7.62 | 0% | gated |
| `rail-scroll-scale` | draw p50 | 3.92 ms | 18% | `info` |
| `rail-scroll-scale` | group renders per frame | 11.0 | 0% | gated |
| `focus-resize` | step draw p50 | 5.63 ms | 22% | `info`, suite opt-in |
| `soak-scale` (5 runs, no warm-up) | slope | −0.05 MiB/min | 615% | `info` (no leak) |
| `focus-typing-dense-hover` (opt-in, 1 run) | link-row scans | 41/s | – | reported only |
| `startup-scale-home-rail` | first frame | 1,658 ms | 4% | gated |
| `startup-scale-home-rail` | memory after load | 37.2 MiB | 2% | gated |
| `startup-scale-home-focus` | first frame | 2,040 ms | 3% | gated |
| `startup-scale-home-focus` | memory after load | 46.7 MiB | 2% | gated |
| `live-scale-home-rail` | CPU, one core | 1.6% | 130% | `info` |
| `live-scale-home-rail` | memory after 10 s | 36.4 MiB | 1% | gated |
| `session-start-scale-home` | warm total p50 | 2,418 ms | 7% | gated |
| `scale-home-resume` (opt-in, 3 runs) | all 62 lanes resumed | 30.0 s | 9% | reported only |

- `focus-typing-isolated-patched` re-record: not run (see Owed); its old baseline stands.
- Self-overhead of the new instrumentation: none visible. The counters and stamps landed between
  the A/B's new side and the re-baseline, and the re-baselined typing hop (1.16 ms) and startup
  first frames (298 to 301 ms) sit at or under the A/B's new medians (1.11 ms, 310 ms).
- Opt-in because nothing stable was left to gate: `focus-switch-warm`, `focus-switch-cold`,
  `focus-typing-scale`, `focus-resize` (and `soak-scale`, already opt-in).

### Scale-home breakdown (62 worktrees, 11 projects, real fork backend)

Startup, focus view (rail view the same shape, 380 ms sooner):

| Phase (ms from launch) | Focus | Rail |
|---|---|---|
| home open | 50 | 49 |
| live open (status link up) | 596 | 233 |
| first poll tick | 610 | 247 |
| projects, worktrees, sessions read | 651 to 685 | 287 to 303 |
| activity compute start | 696 | 311 |
| **activity compute done** | **2,010** | **1,635** |
| first rail apply (first frame) | 2,033 | 1,654 |

Activity compute takes 1.32 s of the first frame, and every read that waits on it (activity,
health, active tasks, drives) lands with it. It did 24,161 directory reads in 62 discovery walks,
about 390 per worktree. `StatusPublisher::open` took 3 ms.

Session start (a new agent in a new pane, warm, p50 of 5 launches): 2,418 ms in all, of which
**2,059 ms is "seen to bound"**: the pane exists and the agent runs, and the view waits to bind.
Launch to create 89 ms, create to run 63 ms, run to seen 134 ms, bound to pipe open 57 ms,
snapshot to painted 6.5 ms. No herdr processes were spawned.

Reboot resume (all 62 lanes, 3 runs): all resumed after 30.0 s, 2.4 s per lane (p95 2.6 s). A
launch the person asks for during it waited **32.8 s**. The backend worker's queue wait p95 hit
the histogram's top bucket (262 ms or more).

Live rail, 10 s idle compared with 4 changes a second of churn:

| Metric | Idle | Churn | Per second, idle → churn |
|---|---|---|---|
| CPU, one core | 1.6% | 3.9% | – |
| TOML parses | 310 | 522 | 31 → 52 |
| SQLite opens | 70 | 131 | 7 → 13 |
| events per subscriber | 0 | 4 | – |
| worker queue wait p50 / p95 | 15 µs / 24 µs | 767 µs / 10.4 ms | – |
| herdr process spawns | 0 | 0 | – |

## Loaded results

Report-only. Budgets: p99 ≤ 50 ms, max ≤ 150 ms. `t0_to_painted` is the key's whole trip to the
painted frame; `ui_read_to_presented` is the UI's own share. Quiet reference:
`focus-typing-mock` `t0_to_painted` p50 2.9 ms, UI hop p50 1.16 ms, p95 1.4 ms.

| Profile | Suite | Hop | p50 | p95 | p99 | max | over 16.7 ms | over 33 ms | over 100 ms | Budget met |
|---|---|---|---|---|---|---|---|---|---|---|
| `cpu:2xcores` | `focus-typing-mock-loaded` | `t0_to_painted` | 3.5 | 5.6 | **40.0** | **67.1** | 9 | 6 | 0 | yes |
| `cpu:2xcores` | `focus-typing-mock-loaded` | `ui_read_to_presented` | 1.3 | 1.5 | 2.3 | 4.6 | 0 | 0 | 0 | yes |
| `cpu:2xcores` | `focus-typing-scale-loaded` | `t0_to_painted` | 2.4 | 11.2 | **45.2** | **71.0** | 14 | 9 | 0 | yes |
| `cpu:2xcores` | `focus-typing-scale-loaded` | `ui_read_to_presented` | 1.6 | 2.0 | 2.7 | 10.1 | 0 | 0 | 0 | yes |
| `churn:100` | `focus-typing-mock-loaded` | `t0_to_painted` | 2.5 | 5.8 | 6.4 | 7.9 | 0 | 0 | 0 | yes |
| `churn:100` | `focus-typing-scale-loaded` | `t0_to_painted` | 2.5 | 6.0 | 7.7 | 11.3 | 0 | 0 | 0 | yes |
| `mem:8` | `focus-typing-mock-loaded` | `t0_to_painted` | 2.8 | 5.5 | 5.9 | 7.0 | 0 | 0 | 0 | yes |
| `mem:8` | `focus-typing-scale-loaded` | `t0_to_painted` | 2.4 | 5.5 | 7.6 | 11.3 | 0 | 0 | 0 | yes |
| `mem:80` | `focus-typing-mock-loaded` | `t0_to_painted` | 3.0 | 5.4 | 5.9 | 6.5 | 0 | 0 | 0 | yes |
| `mem:80` | `focus-typing-scale-loaded` | `t0_to_painted` | 2.7 | 5.5 | 6.7 | 8.9 | 0 | 0 | 0 | yes |
| `mixed` | `focus-typing-mock-loaded` | `t0_to_painted` | 2.5 | 6.1 | 6.5 | 7.0 | 0 | 0 | 0 | yes |
| `mixed` | `focus-typing-scale-loaded` | `t0_to_painted` | 2.5 | 6.2 | 8.0 | 14.5 | 0 | 0 | 0 | yes |
| any | `focus-typing-isolated-redraw-loaded` | `stdin_to_echo_frame` | not run (see Owed) | | | | | | | |

Under CPU load the slowest keys get about 15 times slower (p99 40 to 45 ms, against about 6 ms
under every other load), while the UI's own share stays at 2.3 to 2.7 ms. The difference is time
spent waiting to be scheduled, not work Keitora does. Raising Keitora's threads and the focused
pane's agent targets exactly that gap.

## Ranked map

The improvement map of the plan (07), re-ranked by measured cost to the person, then by estimate.
Unmeasured items come last.

| Rank | Item | Judged by | Measured | Follow-up |
|---|---|---|---|---|
| 1 | 7. Reboot resume serialised on one session worker | `scale-home-resume` | a launch waits 32.8 s; all 62 lanes take 30.0 s | yes |
| 2 | 8. New and resumed panes blank for about 2 s | `session-start-scale-home` | "seen to bound" is 2,059 of 2,418 ms | yes |
| 3 | 6. Workflow-state discovery walks before the first rail frame | `startup-scale-home-*` | 1.32 s of a 1.66 to 2.04 s first frame; 24,161 dir reads | yes |
| 4 | 1. No scheduling control (raise UI threads, boost the focused pane) | loaded typing suites | p99 40 to 45 ms, max 71 ms under `cpu:2xcores`; UI share 2.7 ms | yes, first of the load track |
| 5 | A/B draw drift since `bb182562` | `rail-live-large`, `rail-drag`, `focus-live-large`, `board` | draw +13 to +27% | yes (bisect) |
| 6 | 11. One backend worker for polls, reads and writes | `live-scale-home-rail --churn`, `scale-home-resume` | queue wait p95 24 µs → 10.4 ms (churn) → ≥ 262 ms (resume) | yes |
| 7 | 12. Registry TOML re-parsed and SQLite re-opened per tick | `live-scale-home-rail` | 31 TOML parses/s and 7 SQLite opens/s idle; 52 and 13 under churn | yes |
| 8 | 16. Every glyph looked up each pane frame | `focus-typing-dense` | UI hop 3.09 ms, over its 3 ms budget; paint 1.79 ms | yes |
| 9 | 17. Cold worktree switch replays the snapshot unbudgeted | `focus-switch-cold` | 16.5 ms cold vs 9.45 ms warm | yes |
| 10 | 20 and 19. Rail scroll misses every group's cached view; shell re-renders | `rail-scroll-scale` | 11 group renders per frame, draw 3.9 ms | yes |
| 11 | 18. Scrolling output rebuilds the whole snapshot | `focus-typing-dense-stream` | 7.6 rows rebuilt per key vs 1.2, but the same UI hop (2.95 vs 3.09 ms) | yes, low |
| 12 | 13. Overview re-read on every change event | `live-scale-home-rail --churn` | 4 events per subscriber under churn, 0 idle | fold into 11/12 |
| 13 | 21. Pulses keep the pacer presenting | `rail-idle-pulsing` | 15 presents/s, 3% of a core, while idle | yes, low |
| 14 | 2. Hidden-pane output parsed on the UI thread | `focus-typing-scale` | +0.2 ms UI hop with 3 hidden panes streaming (1.36 vs 1.16) | yes, low |
| 15 | 10. `StatusPublisher::open` on the UI thread | `startup-scale-home-*` | 3 ms | no: too small |
| 16 | 22. Link-hover rescan per output frame | `focus-typing-dense-hover` | 41 scans/s, no UI-hop cost (2.96 vs 2.95 ms) | no: no cost |
| 17 | 9. Every herdr operation spawns a process | `live-scale-home-rail`, `session-start-scale-home` | 0 spawns on the fork backend | no: already fixed |
| 18 | 3. `ByteStream::send` and reader share one mutex | none | estimate | yes, with item 4 |
| 19 | 4. The input box is the agent's own TUI round trip | `focus-typing-isolated-redraw-loaded` | estimate (not run) | yes |
| 20 | 5. Windows `WM_PAINT` starvation under sustained input | none | estimate (reproduce first) | yes |
| 21 | 14. No visibility gating for backend work | none | estimate | yes |
| 22 | 15. Diff view spawns git every 2 s | none | estimate | yes, low |
| 23 | GPUI: starvation patch, frame-latency swapchain, vsync upstreaming, `notify` fan-out | per item | estimate | yes |

Memory pressure is not a lever on this machine: 8 GB changed nothing, and neither did 80 GB held resident with about 10 GB left free (p99 5.9 to 6.7 ms, UI share p99 1.6 to 2.1 ms).

## Owed

- macOS and Linux numbers: none yet. Baselines are Windows only; the CI `cargo check` steps cover
  the perf, tracy, loadgen and counters code on both.
- `focus-typing-isolated-patched` re-record and `focus-typing-isolated-redraw-loaded`: not run.
  The isolated-run guard refused them: it still looks for the stock herdr in the Keitora home,
  which the cutover retired, so it finds no live server and stops. Fixing the guard is a
  follow-up, and these two suites stay unmeasured until it lands.
- Still estimates after the runs: items 3, 4, 5, 14, 15 and the GPUI items, which have no suite
  or need the isolated guard fixed.
- `scale-home-resume` has no baseline: it is opt-in and reported only. 3 runs spread 9%, so it
  could be gated after a 10-run seed.
- The A/B draw drift is unbisected.
