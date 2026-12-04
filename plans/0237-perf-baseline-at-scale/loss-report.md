# Loss report

Compared the proposal (`../0237-perf-baseline-at-scale.md`) and the Plan/Refine feedback against
`00-index.md` … `07-improvement-map-and-results.md` after Singletonize.

**Preserved:** goal, scope, suite classes, A/B and re-baseline, all new mock suites, the scale Test
home, session start, load track, Tracy, results deliverables, all 22 map items and the GPUI
section, all risks, and every user decision (scale, sandbox-only, cross-platform, map-only scope,
A/B first, demotion undecided, focused-pane boost first, compose box conditional, Tracy, ~3k dirs,
quiet-window pauses, one isolated-run go-ahead per session).

**Modified (justified in the docs):** counters registry moved to the leaf crate
`keitora-probe-counters` (stream/terminal can't reach core); the in-process live guard can't see the
live server from a Test home, so the Windows live-snapshot bracket is the guard and non-Windows
scale-home runs need `--allow-unguarded-live`; no new boot path (boot already uses the live backend
when given a home); `--mitigations` deferred to the scheduling follow-up; Linux containment is
process-group only; soak opt-in; new suites gated only once stable; re-baseline after the code
stages, with this task's overhead attributed against the A/B's new medians.

**Intentionally dropped:** real agent launch cost, real-home measurement, the compose box, a
build-demotion default, photon-level measurement (documented as manual), fixes, CI perf gating,
macOS/Linux numbers.

**Unintentionally dropped → restored:**
- U1 Windows-only memory metrics in gates → cross-platform `ProcessProbe.memory` with `memory_source`.
- U2 isolated runs unbracketed → every `--live` run bracketed on Windows.
- U3 item 10 unmeasured → `status_publisher_open` stamps.
- U4 item 22 unmeasured → `link_row_scans` counter + `focus-typing-dense-hover`.
- U5 pacer re-arms uncounted → recorded as intentional (needs a GPUI patch; belongs to the fix).
- U6 reboot resume unmeasured → `scale-home-resume` suite.
- U7 upper bound → `large` (100 worktrees) already covers it; `scale-2x` opt-in.
- U8 macOS/Linux enforcement → CI `cargo check` steps for the perf/tracy/loadgen/counters code.
- U9 research not reproducible → research sources appendix and the mitigation design in 07.
