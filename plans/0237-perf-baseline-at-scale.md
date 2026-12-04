# 0237 — Perf baseline at real scale, and staying snappy under load

## Goal

Keitora must feel instant at the scale it is actually used: **11 projects × 4–7 worktrees
(≈45–77 worktrees)**, many of them running agents and builds at the same time. The mock `large`
world already has more worktrees (12 projects, 100 worktrees), so the gap is not row count: every
default suite runs on the Demo world, typing is measured on the 11-worktree `normal` world, and
startup, session start, switching and background cost are never measured against the real backend
or under machine load. This work:

1. Extends the existing perf harness (`tools/keitora-perf`, `scripts/perf.ps1`,
   `keitora-harness perf …`) so it measures the user-facing latencies that matter at that scale —
   input latency, cold startup, session start, worktree switch, render, background cost — in a
   **sandbox** (Demo world or a Test home with its own isolated keitora-herdr server; never the live
   home or live herdr).
2. Adds a **machine-under-load** track: a portable load generator plus typing suites that report
   tail latency (p95/p99/max, hitch counts) with and without mitigations.
3. Records fresh baselines on current `main` and produces a **ranked improvement map**: every
   finding tied to code (`file:line`), its scaling factor, an estimated cost, and the probe that will
   prove a fix. Fixes themselves land as follow-up tasks, each gated by the new suites.

**Cross-platform is a hard rule.** Every new interface (load generator, scheduling policy, process
metrics, tracing) is one Rust API with Windows, macOS and Linux backends; anything one OS can't do
reports `Unsupported` and degrades, never fails. Windows-only metrics never enter the gate.

## Scope

**In**
- Re-baseline every existing suite on `main` (the committed file mixes six recording commits from
  before the GPUI cutover, two `-dirty`; `grid-live-large` has no baseline at all).
- A `scale` mock scenario (11 projects × 4–7 worktrees; plus `scale-2x`), and removal of the
  hard-coded "12 groups" in the suite checks.
- New mock suites: worktree switch (warm and cold, past the 4-pane cap), typing at scale (rail
  expanded, ticks running, hidden panes streaming), dense-screen typing (200×60), rail scroll,
  resize, soak (memory slope).
- A live-shaped **scale Test home**: real git repos and `git worktree add` worktrees under
  `D:/scratch` (placeholder names), Unreal-like directory trees, some worktrees with and without
  `WORKFLOW_STATE.json`, a hook-churn generator, and its own kill-on-close keitora-herdr server. Lets
  `perf startup` / `perf live` / a new `perf session-start` run against the real backend.
- Counters the research says we're blind to: backend worker queue wait, herdr CLI spawns, SQLite
  opens, TOML parses, directory reads, main-thread wakeups, snapshot rows rebuilt, glyphs painted,
  hidden-pane pump time.
- `tools/keitora-loadgen` (cpu, process churn, memory, io, mixed), run inside a kill-on-close
  container on every OS; typing suites gain `--load <profile>` and `--mitigations <set>`.
- Tracy zones on the keystroke path (the `gpui-pre-ztracing` crate's `tracy` feature) for
  profiling sessions; off in normal builds.
- The improvement map and baseline report (artifact + `plans/0237-perf-baseline-at-scale/results.md`).

**Out (follow-up tasks, each measured by this work's suites)**
- Implementing the fixes in the improvement map (scheduling policy, off-thread VT parsing, worker
  split, discovery rewrite, herdr socket API, GPUI patches…) — including the cheap ones. Each
  becomes its own task, judged against these suites. This task measures and maps only.
- Photon-level measurement (Typometer / high-speed camera) — documented as a manual method only.
- CI gating (hosted runners have no GPU; perf stays local, as today).
- macOS/Linux baseline numbers — the suites must build and run there, but numbers are owed until
  someone runs them on those machines.

## Architecture

```
keitora-perf (runner, gate)  ──►  keitora-harness perf <kind> --scenario … [--home …] [--load …]
        │                               │
        │                               ├─ Demo world (mock)          — default suites, gated 10%
        │                               └─ scale Test home + isolated — opt-in suites, gated 10%
        │                                  keitora-herdr (own Job/pgrp)
        │
        └─ loaded suites ──► keitora-loadgen (contained) — report-only, absolute budgets
```

Three suite classes:

| Class | Backend | Gate | Runs by default |
|---|---|---|---|
| mock | Demo world (`normal`, `large`, new `scale`) | 10% regression | yes |
| scale-home | Test home with real git worktrees + isolated keitora-herdr | 10% regression | opt-in (`--live scale-home`) |
| loaded | mock or scale-home + loadgen | absolute budgets, report-only | opt-in (`--load …`) |

## Technical design

### 1. Old-vs-new A/B, then re-baseline
The first mock run on `main` (2026-12-03, on a busy machine with roughly half its CPU in use)
failed 21 of 48 gated metrics against `baselines.json`, mostly by 20–60%. The baselines were
recorded ~800 commits earlier, so drift and load noise can't be told apart from that run alone.

- `bb182562` is not an ancestor of public `main` (public history is squashed) but the object is
  present in the local clone. It predates the cutover: its runner is `gpui/perf`, driven by
  `scripts/gpui-perf.ps1`, with the pre-subcommand CLI. Only 27 of the baseline metrics were
  recorded there; the rest came from five other commits (two `-dirty`).
- Procedure: check `bb182562` out into a scratch worktree and build its runner and app with its own
  script. A small driver script alternates **whole invocations** (old runner `--runs 1`, new runner
  `--runs 1`, repeated 10 times), each writing its own out dir, so machine load hits both builds
  equally. Compare only suites and metric paths present in both eras (the driver maps renamed
  suites and drops the rest). Two runners can't interleave inside one invocation; alternation is
  the defined method.
- The A/B is diagnostic: raw outputs stay local; only conclusions go into the results doc.
- Report per metric: old median, new median, delta, and whether the gap survives interleaving.
  Real regressions become entries in the improvement map with the commit range to bisect.
- Then `pwsh scripts/perf.ps1 --update-baselines --runs 10` on `main` on a quiet machine, committed
  with the commit sha in `source`, following the per-machine fingerprint rules (a full update
  replaces the fingerprint; a partial update on a different machine is refused). This also seeds
  `grid-live-large`, which is in `suites.rs` (~428) but has no entry in `baselines.json`.

### 2. `scale` scenario (mock)
- `crates/keitora-demo/src/scenario.rs` (`large()` at ~314-465) is generalised to take project and
  worktree counts; `scale` = 11 projects with 4–7 worktrees each (deterministic spread),
  `scale-2x` doubles worktrees. Names stay `proj-NN`.
- Suites that hard-code 12 groups (`tools/keitora-perf/src/suites.rs` ~223, ~322, ~524, and the
  tests at ~763-895) read the expected count from the scenario instead.
- `scale` is smaller than `large`; its value is the realistic per-project spread, and it is the
  world the new typing and switch suites run on.

### 3. New mock suites
| Suite | Measures | Gated metric |
|---|---|---|
| `focus-switch-warm` / `-cold` | lane selection → that lane's pane first painted, cycling 8 worktrees (cold exceeds `MAX_PANES`=4, `focus/mod.rs:120`) | `switch.to_painted.p50_ms` (new) |
| `focus-typing-scale` | typing with `scale` expanded, ticks every 250 ms, up to 3 hidden mock panes (`MAX_LOAD_PANES`, `cli.rs:71`) emitting TUI-style redraws | `ui_read_to_presented.p50`, p95 info |
| `focus-typing-dense` | typing on a 200×60 dense screen, plus a streaming variant | `ui_read_to_presented.p50`; new `paint_us`, `rows_rebuilt` |
| `rail-scroll-scale` | wheel-scroll the fully expanded rail | `draw.p50_ms`, group renders/frame |
| `focus-resize` | window resize steps with live mock panes | draw per step |
| `soak-scale` | 5 min `perf live` + a flooding pane | memory MiB/min (slope) |

`show_lane` (`focus/probe.rs:120`) selects a lane and waits for the target key only. The switch
suite drives selection through the rail's click handler, stamps the click, and stamps the new
pane's first presented frame (a new trace kind: `FrameTrace` hops are keystroke-shaped today).
Hidden mock load panes need a mock path for `--load-panes` (rejected for mock today,
`tools/keitora-harness/src/cli.rs` ~1293). `paint_us`, `switch.to_painted` and `rows_rebuilt` are
new metrics. `focus-typing-scale` is the mock, at-scale counterpart of 0086's isolated typing with
0–3 load panes.

### 4. Scale Test home (live-shaped)
- `tools/keitora-test-home` gains a `--world scale` kind: 11 scratch git repos, 4–7
  `git worktree add` each, an Unreal-like tree (~3k dirs, wide, depth ≤4 below the root:
  `Content/`, `Plugins/`, `DerivedDataCache/`) in some, `WORKFLOW_STATE.json` present / absent / branch-mismatched in a mix.
  Builds on `seed.rs`, which already does `git worktree add` and writes `WORKFLOW_STATE.json`.
  Discovery walks only to depth 4 (`MAX_DISCOVERY_DEPTH`) and skips `node_modules`, `target`,
  `.git`, `Saved`, `Intermediate` and dot-dirs, so the synthetic tree is wide (it reaches the
  2,000-dir cap by breadth) rather than deep. The root comes from a `--dir` flag with an env
  default, with a free-space check before seeding; it is deleted by exact path.
- `perf startup` and `perf live` run on a home. Today `takes_home()` is false for `Run::Measure`,
  `run_settings` returns `without_homes`, and perf boots always show Demo data
  (`cli.rs:516-521, 1332`), so this needs a new data-source path through boot (Measure + home →
  live backend), not just a flag.
- **Isolation follows the existing `session-smoke` arrangement**, not a temp `KEITORA_HOME` alone.
  The app's state (registry, config, data, its own kill-on-close server) lives under the Test home
  via the `KEITORA_*` overrides (Windows known folders ignore `APPDATA`). The live-server guard
  reads the **real** home **read-only** to identify the live herdr before and after
  (`read_live_server`, `tools/keitora-harness/src/session_smoke.rs` ~391), as 0118 D10 requires:
  with only a temp `KEITORA_HOME` the guard finds no live server and refuses. `HERDR_*`/`XDG_*` are
  stripped. The run fails unless the live server is unchanged.
- Server binary: the keitora-herdr fork, passed with `--herdr-patched-bin` as
  `--live isolated-patched` does (same default path); a missing binary is a broken run (exit 2).
- New `perf session-start`: N launches of the fake agent on the Test home's kill-on-close server,
  stamping `session_launch` → `host.create` → `run_agent` → `wait_seen` → `bind_as` →
  `PipePort::open` → first snapshot → first painted frame, plus herdr CLI calls per launch. Promotes
  `session-smoke`'s ungated steps (`tools/keitora-harness/src/session_smoke.rs`).
- New startup phases: `home::open`, `StatusLink::start`, `server.ensure()` (adopted/started),
  `run_once`, each `load_all` read, first rail apply, Activity `compute` with per-worktree
  `discover` dirs visited.
- A hook-churn generator bumps session/task revisions per project at a set rate.
- Live-snapshot checks (`scripts/live-snapshot.ps1`) bracket every run on Windows. Its Test-home
  fixture detection matches `proj`/`other-proj`/`shared-tools`; the scale world's `proj-NN` names
  are checked against that matching so a scale fixture is neither mistaken for nor missed as a leak.
- `keitora-perf` gains `--live scale-home`. As with `--live isolated-patched`,
  `--update-baselines` with it requires `--only` naming those suites alone
  (`tools/keitora-perf/src/cli.rs` ~210).

### 5. Counters
A small cross-platform counters registry in a new leaf module of `keitora-core`
(`keitora_core::probe_counters`, distinct from the overlay sampler in `keitora_core::perf`), so
`keitora-live`, `keitora-stream`, `keitora-terminal` and `keitora-app` can all reach it. Static
atomics, compiled to no-ops unless a `perf-counters` feature is on; `keitora-app`'s `perf` feature
turns it on through the dependency chain, and the app-local `keitora-app/src/counters.rs` reads it
when writing reports. Reported in every run: backend worker queue wait p50/p95, herdr CLI spawns, SQLite opens,
TOML parses, dir reads, main-thread wakeups, events per subscriber, glyphs painted, rows rebuilt,
pump µs split visible/hidden. Process metrics (CPU, RSS, page faults) through `sysinfo` plus a
per-OS fault counter behind one trait (`GetProcessMemoryInfo` / `getrusage` / `/proc/<pid>/stat`).
This is new work: today's `proc_stats.rs` is Windows-only (`None` elsewhere).

### 6. Load track
- `tools/keitora-loadgen`: profiles `cpu:N` (N = logical cores and 2×), `churn` (50–200 short
  child processes/s), `mem:G` (sized from free RAM minus a margin), `io` (write+fsync into a scratch
  dir), `mixed`. Always contained: Job object (Windows), process group + kill on exit (macOS), cgroup
  or process group (Linux); hard duration cap.
- `keitora-fake-agents` gains an Ink-like mode that redraws a box on every key, selected by an env
  var (`KEITORA_FAKE_AGENT_MODE=redraw`) because roles today come from the executable stem and
  argument shape. The isolated typing suite uses it, so it measures agent-style echo, not a shell's.
- Invocation: `keitora-perf --load <profile>` selects the loaded suites (mock, and with
  `--live isolated-patched` the isolated one). `keitora-perf` spawns `keitora-loadgen`, waits for
  its ready line, runs the suites and stops it; the loadgen contains its own children. The harness's
  `perf typing` only records the profile it is given (`--load-label`) in its report. Loaded suites
  carry a `report_only` class in `suites.rs`: they never fail the 10% gate, are never written by
  `--update-baselines`, and are judged against absolute budgets instead.
- `--mitigations` is not added here, since there is nothing to switch yet. The scheduling-policy
  follow-up adds it with named switches, and the loaded suites then compare off vs on.
  Report p50/p95/p99/max for key→painted, `ui_read_to_presented`, `stdin_to_echo_frame` (isolated
  only), and hitch counts >16.7/33/100 ms. Absolute budgets to start (estimates): p99 < 50 ms,
  max < 150 ms at `cpu:2N`.
- Containment defaults: Job object (Windows); process group + kill on exit (macOS, Linux). Linux
  cgroups are used only when a delegated user cgroup exists, never required.

### 7. Profiling
`--features tracy` on `keitora-app` adds the registry crate `gpui-pre-ztracing` (0.3.14, which has
a `tracy` feature; it is not under `vendor/`, and `vendor/` is outside the workspace, so this is a
keitora-app dependency and feature) and Keitora zones on the keystroke path (key-down →
stream write → echo read → pump → prepaint → present). Per-OS companions are documented, not built:
PresentMon (Windows), Instruments/`os_signpost` (macOS), `perf`/Wayland presentation timestamps
(Linux).

### 8. Orchestration scripts and platforms
`scripts/perf.ps1`, `scripts/test-home.ps1` and `scripts/live-snapshot.ps1` stay PowerShell (pwsh
runs on all three OSes). `perf.ps1` drops the hard-coded `.exe` suffix and `-j 4` (resolve the
binary per OS; default job count). `live-snapshot.ps1` uses `Win32_Process` CIM and stays
Windows-only; on macOS/Linux the in-app live-server guard is the only check, and the README says so.
Everything new in Rust (`keitora-loadgen`, counters, process metrics, the scale world) builds on all
three, checked with `scripts/cross-check.ps1`; `keitora-loadgen` joins the workspace `members`.

## Improvement map (research findings, to be confirmed by the suites)

All costs are estimates from reading code, at ~60 worktrees; the suites above turn each into a
number. Ranked by user-visible impact.

**Input under load**
1. No scheduling control anywhere: UI, stream threads, herdr, agents, builds all at default priority
   (`keitora-stream/src/stream.rs:923-937`, `keitora-live/src/server/lifecycle.rs:2001-2025`).
   → cross-platform `SchedulingPolicy` (raise UI + I/O threads; **boost the focused pane's agent**
   — the user's highest-confidence item; App Nap hold on macOS). Demoting builds is **undecided**:
   the load suites measure it as one mitigation among others, and the default is chosen once the
   rest are in.
2. Pane output for every pane, hidden included, is VT-parsed on the UI thread, up to 256 KiB per wake
   (`stream.rs:21`, `focus/pane.rs:1194-1218`). → per-pane parse thread (Alacritty/Ghostty model),
   or at least a small hidden-pane budget.
3. `ByteStream::send` and the reader share one mutex (`stream.rs:1033`, `739-775`) — priority
   inversion under load.
4. The "input box" is the agent's own TUI: every key round-trips through the agent process. Local
   predictive echo is not recommended (local server, full-redraw TUIs). A native compose box is
   **out** unless it keeps the agent's live slash-command and @-mention completion — so the fix here
   is making the agent's round trip fast (items 1–3), not replacing it.
5. Windows `WM_PAINT` starvation under sustained input (upstream zed#61469, unfixed) — reproduce,
   then patch the vendored GPUI.

**Startup and session start**
6. `WORKFLOW_STATE.json` discovery walks up to 2,000 dirs (depth 4) per worktree under the activity
   lock on the single backend worker (`crates/keitora-core/src/activity/workflow.rs` ~261-290,
   ~375-390; `activity/mod.rs:333-349`). Worktrees with no matching file re-walk every 30 s
   (`PROBE_INTERVAL`), matched ones every 300 s; they all start together, so their walks line up.
   The rail's first fill waits on it (`Slot::Activity` is an initial read joined in `load_all`,
   `crates/keitora-app/src/store.rs` ~317-325). Est. 1.6–8 s stall per 30 s with ~40 unmatched
   worktrees; tens of seconds on a cold cache.
7. Reboot resume is serialised on one session worker despite `resume_concurrency` 3
   (`sessions/recovery.rs:238, 336`); user launches are refused meanwhile. Est. 2.5–3.5 min at 60.
8. Resumed panes stay blank ≥2.1 s: bind waits for the 2 s early-exit watch
   (`sessions/mod.rs:1355, 1387`, `pane_io.rs:45`).
9. Every herdr operation spawns `herdr.exe` (`server/herdr.rs` `run_bounded`); 25–45 per resumed
   launch, ~48/min at idle. → one kept-open API connection.
10. `StatusPublisher::open` (→ `beat`) takes the `status.db` lease with a 1 s busy timeout
    (`keitora-tasks/src/status_store.rs:324`) on the UI thread before the window opens
    (`keitora-core/src/status/publisher.rs` ~85-123).

**Background cost**
11. One backend worker serves polls, reads and writes; ticks queue unbounded (`poll.rs:556-586`) and
    every write is followed by a full poll pass on the same worker (`exec.rs:380-391`), so queued
    reads and the next write wait behind it.
12. Registry/TOML re-parsed 25–40× and SQLite opened 35–45× per tick (`registry_view.rs:63`,
    `projects/overview.rs:64`).
13. `SessionsChanged`/`TasksChanged` carry no project → all 11 overviews re-read (`poll.rs:367-372`,
    `crates/keitora-app/src/store.rs:291-301`).
14. No visibility gating for backend work: polls and timers keep running while the window is
    minimised (pulses already stop: per 0091 a hidden window gets no vsync wakes or `WM_PAINT`).
15. Diff view: `OIDS_TTL` (`keitora-core/src/diff/mod.rs:56`, 2 s) equals the view's `POLL`
    (`keitora-app/src/diff/mod.rs:68`, 2 s), so git spawns every 2 s; recursive watcher with no
    ignore list (`diff/watch.rs:191`).

**Render**
16. Every glyph re-looked-up and re-inserted each pane frame (`focus/element.rs:460-462` → GPUI
    `paint_glyph`); est. 1.5–3 ms on dense 200×60 screens.
17. Cold worktree switch past 4 panes replays the snapshot unbudgeted on the UI thread
    (`crates/keitora-terminal/src/model.rs:923-933`); est. 3–8 ms + IPC.
18. Scrolling output rebuilds the whole snapshot; byte-at-a-time FNV row hash
    (`crates/keitora-terminal/src/render.rs:98-114`).
19. Each pane frame re-renders the shell and the `RailView` root (`rail/mod.rs:2024-2195`). 0089/0091
    made groups cached views and judged the root cheap; this is a cost to measure at scale with the
    rail expanded, not a known defect.
20. Rail scroll misses every group's cached view (bounds must match exactly,
    `vendor/gpui-pre/src/view.rs:545`); no virtualization.
21. Pulses keep the pacer re-arming each vblank (0091's owed V3, recorded there as out of scope).
    `rail-idle-pulsing` CPU stays info, as 0091 decided; a fix is judged on presents/s and CPU.
22. Link-hover rescan per output frame (`pointer.rs:318-401`); per-frame `ShapedLine` clones and map
    allocations (`element.rs:59-81`).

**GPUI**: the vendored snapshot (`zed@f126950`) already carries the upstream text-layout and
cached-view fixes; candidates are the starvation patch (#5), a frame-latency-waitable swapchain
experiment behind a switch (Linux: wgpu `desired_maximum_frame_latency: 1`), upstreaming our vsync
patch (cf. zed#66796), and auditing `window.refresh()` / `cx.notify` fan-out.

## Dependencies
- Existing harness: `tools/keitora-perf`, `tools/keitora-harness`, `tools/keitora-probe`,
  `tools/keitora-test-home`, `keitora-fake-agents`, `crates/keitora-app/src/focus/{probe,frame_trace,isolated}.rs`.
- keitora-herdr fork binary for scale-home and isolated suites.
- Disk: ~77 worktrees of scratch repos under the `--dir` root (small files; well under 1 GB expected).

## Risks
- **Touching the live home or live herdr.** Mitigated by Test-home-only paths, `KEITORA_*`
  overrides, stripped `HERDR_*`/`XDG_*`, kill-on-close servers, and live-snapshot before/after.
- **Noise.** Loaded suites are report-only; scale-home suites need a quiet machine; baselines are
  per-machine.
- **The load generator destabilising the box.** Hard caps on duration and memory, contained
  processes, never run alongside real builds.
- **Scope creep into fixes.** This task only measures and maps; each fix is its own task.
- **macOS/Linux.** Code must build there (`scripts/cross-check.ps1`); numbers are owed.

## Decisions (Plan stage, 2026-12-03)
- Scope: framework + baselines + improvement map only; every fix is a follow-up task.
- Run the old-vs-new interleaved A/B before re-baselining.
- Build demotion: undecided until the other mitigations are measured; boosting the focused pane is
  the confident first step.
- Compose box: not pursued unless it keeps live slash/@ completion.
- Tracy is in scope (feature flag + keystroke-path zones).
- Scale home: ~3k dirs per heavy worktree is representative enough (wide, since discovery stops at
  depth 4).

## Grilling decisions (Refine, 2026-12-03; self-resolved from code and prior plans)
- **Session start uses the fake agent only.** No real `claude`/`codex` launches (no network, no cost,
  deterministic). Real-agent startup cost is out of scope.
- **Never measure on the real home.** A second Keitora on the user's home could adopt the live
  herdr; the scale home is the stand-in. Real-home numbers come only from the user's own app,
  if ever, not from the harness.
- **New mock suites enter the gate only when stable.** Each is seeded with
  `--update-baselines --only <suite> --runs 10`; a metric whose 10-run spread (max−min over median)
  exceeds 10% stays `info` until made stable, as 0088 did for frame deltas.
- **The map is re-ranked by measurement.** After the suites run, each map item gets its measured
  number or stays marked "estimate"; ranking is by measured user-visible cost, then by estimate.
- **Follow-up tasks are created at Finalization**, one `./keitora task new` per map item worth
  doing (tagged `perf`), each naming the suite that judges it. The focused-pane boost is first.
- **Deliverables:** `plans/0237-perf-baseline-at-scale/results.md` (baselines, A/B verdicts, the
  ranked map) plus a private artifact for reading; raw run outputs stay local and scrubbed.
- **The old commit builds with cargo alone** (its `gpui/perf` runner and app) — to be confirmed at
  the start of implementation; if it needs the Tauri/JS toolchain, the A/B drops to the suites the
  cargo-only build can run.
- **Linux containment** is process-group based by default; cgroups only when delegated.

- **Quiet-machine runs** (A/B, re-baseline, load suites): implementation pauses at them and the
  user picks a window (agents paused, no builds or games). The load generator never runs beside
  real work. (User, 2026-12-03.)
- **Isolated keitora-herdr runs**: one go-ahead per session at the start of Testing, re-confirmed if
  the machine is busy at that point. (User, 2026-12-03.)

## Open questions
(none open)
