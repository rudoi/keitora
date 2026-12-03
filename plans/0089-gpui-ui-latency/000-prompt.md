# 0089 — implementation entry point

Proposal: `plans/0089-gpui-ui-latency.md` (the Revisions section is binding).
Branch: `llm/andrew/keitora/0089-gpui-ui-latency`. Sequential: each stage is measured and
tested before the next. New logic ships with `#[cfg(test)]` coverage; root
`cargo test --workspace -j 4` stays green; release perf builds use `-j 4`.

| # | Stage | Commit |
|---|---|---|
| 001 | Frame trace: `ui_*` hops from pump wake, render, prepaint, paint, Present, DWM vblank; harness `info` metrics | `feat(perf): split the typing run's UI hop into a frame trace` |
| 002 | Before breakdown (harness, 5 runs) recorded in `plans/0089-gpui-ui-latency/results.md` | `docs(perf): …` (with 003/004 results) |
| 003 | Eager present: output-frame kick (`InvalidateRect`), rate-limited, `--present vsync\|eager` | `perf(gpui): draw a shown pane's output as it arrives instead of at the next vsync tick` |
| 004 | Experiments E2/E3 via `GPUI_DISABLE_DIRECT_COMPOSITION`; E4 judged on the CPU phases; verdicts recorded | `docs(perf): record the UI latency experiments` |
| 005 | Full mock harness (regressions), re-seed `focus-typing-mock` baselines if E1 kept; FRICTION note for #86; optional isolated-patched run | `perf(gpui): lock in the keystroke UI hop baselines` |
