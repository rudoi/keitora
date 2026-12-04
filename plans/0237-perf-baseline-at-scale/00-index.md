# 0237 — Perf baseline at real scale: document index

Source of truth for the original wording: [../0237-perf-baseline-at-scale.md](../0237-perf-baseline-at-scale.md)
(unchanged). These documents split it by concern.

## Goal (short)

Keitora must feel instant at ≈45–77 worktrees (11 projects × 4–7; the scale world is 62), under
machine load. Extend the perf harness to measure the user-facing latencies in a sandbox, add a
machine-under-load track, re-baseline, and produce a ranked improvement map. Fixes are follow-up
tasks.

## Documents

| Doc | Concern |
|---|---|
| [01-baseline-ab.md](01-baseline-ab.md) | Old-vs-new A/B (`bb182562` vs `main`, run first), re-baseline after all code stages, `grid-live-large` seeding, fingerprint rules |
| [02-scale-mock.md](02-scale-mock.md) | `scale`/`scale-2x` Demo scenarios, new mock suites (including the pointer-over-pane hover variant), new metrics, stable-only gating |
| [03-scale-home.md](03-scale-home.md) | Live-shaped scale Test home (`SCALE_WORKTREE_COUNTS`, 62 worktrees), perf on a home, isolation, `perf session-start`, `perf resume`, `--live scale-home` |
| [04-counters-and-tracing.md](04-counters-and-tracing.md) | The `crates/keitora-probe-counters` leaf crate (counters incl. `link_row_scans`, histograms, `stamps`), cross-platform process and memory metrics (`memory_source`), Tracy zones, profiling companions |
| [05-load-track.md](05-load-track.md) | `keitora-loadgen`, redraw fake agent, `--load`, `report_only` suites, budgets |
| [06-platform-and-scripts.md](06-platform-and-scripts.md) | Cross-platform rule, scripts (`perf.ps1` bracket for every `--live` run), cross-check feature sets, CI type-check steps, workspace membership |
| [07-improvement-map-and-results.md](07-improvement-map-and-results.md) | The 22-item map + GPUI, the `SchedulingPolicy` design, results deliverable, re-ranking, follow-up tasks, research sources |

## Dependency order

1. [06](06-platform-and-scripts.md) — platform rules apply to everything; read first.
2. [01](01-baseline-ab.md), A/B half — run first, before any code stage, so the counters, stamps and new suites cannot skew it (quiet window 1).
3. [04](04-counters-and-tracing.md) — the `crates/keitora-probe-counters` leaf crate first (counters, histograms and the `stamps` module), then the call sites and process metrics; they must exist before the metrics in 02, 03 and 05 can be reported.
4. [02](02-scale-mock.md), [03](03-scale-home.md) and [05](05-load-track.md), after 04. Within them: 03 defines `SCALE_WORKTREE_COUNTS` (in `keitora-surfaces`) that 02's `scale` reads, so the world code lands before the `scale` scenario; 02's mock load panes and typing suites are reused by 05; 03's isolation arrangement is reused by 05's isolated suite.
5. [01](01-baseline-ab.md), re-baseline half — after **all** code stages have landed, in a quiet window of its own (quiet window 2); `focus-typing-isolated-patched` is re-recorded in the user-approved isolated-run window.
6. [07](07-improvement-map-and-results.md) — last; consumes numbers from 01, 02, 03, 05.

Suite classes (from the source Architecture section), with every suite id the plan adds:

| Class | Backend | Gate | Runs by default | Suite ids |
|---|---|---|---|---|
| mock (existing) | Demo world (`normal`, `large`) | 10% regression | yes | the existing default suites (`rail-startup-*`, `focus-startup-large`, `rail-live-large`, `focus-live-large`, `grid-live-large`, `rail-idle-*`, `all-surfaces`, `board`, `diff`, `rail-drag`, `focus-typing-mock`, `focus-smoke-mock`) |
| mock (new, 02) | Demo world `scale` | 10% regression once stable (else `info`) | yes, except `soak-scale` and `focus-typing-dense-hover` (opt-in via `--only`) | `focus-switch-warm`, `focus-switch-cold`, `focus-typing-scale`, `focus-typing-dense`, `focus-typing-dense-stream`, `focus-typing-dense-hover` (opt-in, info), `rail-scroll-scale`, `focus-resize`, `soak-scale` (opt-in) |
| isolated (existing) | isolated keitora-herdr | 10% regression | opt-in (`--live isolated-patched`) | `focus-typing-isolated-patched` (re-recorded in the isolated-run window) |
| scale-home (03) | Test home with real git worktrees + isolated keitora-herdr | 10% regression | opt-in (`--live scale-home`) | `startup-scale-home-rail`, `startup-scale-home-focus`, `live-scale-home-rail`, `session-start-scale-home`, and the opt-in `scale-home-resume` (info until stable; reboot-resume timing) |
| loaded (05) | mock, or isolated, + loadgen | absolute budgets, report-only | opt-in (`--load <profile> --confirm-quiet`) | `focus-typing-mock-loaded`, `focus-typing-scale-loaded`, `focus-typing-isolated-redraw-loaded` (the last also needs `--live isolated-patched`) |

## Global decisions (apply to every document)

Plan stage, 2026-12-03:
- Scope: framework + baselines + improvement map only; every fix is a follow-up task.
- Run the old-vs-new interleaved A/B first, before any code stage; re-baseline after all code stages have landed. If the old build fails: one fix attempt, then skip to the re-baseline and record it in `results.md`.
- Build demotion: undecided until the other mitigations are measured; boosting the focused pane is the confident first step.
- Compose box: not pursued unless it keeps live slash/@ completion.
- Tracy is in scope (feature flag + keystroke-path zones).
- Scale home: ~3k dirs per heavy worktree is representative enough (wide, since discovery stops at depth 4).
- Scale world: 11 projects with `SCALE_WORKTREE_COUNTS = [4,5,6,7,4,5,6,7,5,6,7]` = 62 worktrees, defined once in `keitora-surfaces` and shared by the mock `scale` scenario and the scale Test home.
- Counters and the stamp sink live in the leaf crate `crates/keitora-probe-counters` (the stream crate cannot reach `keitora-core`).

Refine / grilling, 2026-12-03:
- Session start uses the fake agent only. No real `claude`/`codex` launches.
- Never measure on the real home; the scale home is the stand-in.
- New mock suites enter the gate only when stable (10-run spread over 10% stays `info`).
- The map is re-ranked by measurement (measured cost, then estimate).
- Follow-up tasks are created at Finalization, tagged `perf`, one per map item worth doing; the focused-pane boost is first.
- Deliverables: `plans/0237-perf-baseline-at-scale/results.md` plus a private artifact; raw outputs local and scrubbed.
- The old commit builds with cargo alone — to be confirmed at the start of implementation; otherwise the A/B drops to the suites the cargo-only build can run.
- Linux containment is process-group based by default; cgroups only when delegated.
- Quiet-machine runs (A/B, re-baseline, load suites): implementation pauses and the user picks a window (agents paused, no builds or games); the load generator never runs beside real work. (User, 2026-12-03.)
- Isolated keitora-herdr runs: one go-ahead per session at the start of Testing, re-confirmed if the machine is busy. (User, 2026-12-03.)
- Scale-home guard: the in-process guard on a Test home cannot see the live server, so on Windows the external `live-snapshot.ps1` bracket (set by `perf.ps1` through `KEITORA_PERF_BRACKETED=1`) is the real guard, and `perf.ps1` brackets every `--live` run on Windows (scale-home, isolated-patched and the isolated loaded redraw suite), not only scale-home; on macOS/Linux a scale-home run is refused unless the user passes `--allow-unguarded-live`.

Standing rules:
- Cross-platform is a hard rule: one Rust API with Windows, macOS and Linux backends; `Unsupported` degrades, never fails; Windows-only metrics never enter the gate. Gated memory comes from the cross-platform `ProcessProbe` (private working set on Windows, `phys_footprint`/RSS on macOS, `Pss`/RSS on Linux) with a recorded `memory_source`; an unsupported reading is `null` (`n/a`, info, not broken).
- CI: macOS and Linux legs type-check the `perf` and `tracy` features and the new crates (`cargo check`, [06](06-platform-and-scripts.md)); no suite runs in CI.
- Out of scope overall: implementing map fixes, photon-level measurement, running or gating perf suites in CI, macOS/Linux baseline numbers.
- Open questions: none open.

## Risks (global)

- Touching the live home or live herdr — Test-home-only paths, `KEITORA_*` overrides, stripped `HERDR_*`/`XDG_*`, kill-on-close servers, live-snapshot before/after on every `--live` run (Windows; `--allow-unguarded-live` elsewhere for scale-home).
- Noise — loaded suites are report-only; scale-home suites need a quiet machine; baselines are per-machine.
- The load generator destabilising the box — hard caps, contained processes, never alongside real builds.
- Scope creep into fixes — each fix is its own task.
- macOS/Linux — code must build there (`scripts/cross-check.ps1`); numbers owed.

## Existing harness this builds on

`tools/keitora-perf`, `tools/keitora-harness`, `tools/keitora-probe`, `tools/keitora-test-home`,
`keitora-fake-agents`, `crates/keitora-app/src/focus/{probe,frame_trace,isolated}.rs`; the
keitora-herdr fork binary for scale-home and isolated suites.

## Where the former open placements landed

- A/B driver: `scripts/perf-ab.ps1` ([01](01-baseline-ab.md)).
- Hook-churn generator: `keitora-test-home churn --per-sec N --seconds S`, driven by `keitora-perf --churn` ([03](03-scale-home.md)).
- Per-OS profiling companion docs: the "Profiling companions" section of `tools/keitora-perf/README.md` ([04](04-counters-and-tracing.md)).
- README wording and the cross-check invocations: [06](06-platform-and-scripts.md).
