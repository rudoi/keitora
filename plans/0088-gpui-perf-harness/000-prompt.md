# 0088 — GPUI perf regression harness: implementation entry point

- Proposal (with its binding **Revisions**): `plans/0088-gpui-perf-harness.md`.
- Branch: `llm/andrew/keitora/0088-gpui-perf-harness`, off the local trunk `gpui-poc`. Local only.
- Sequential: each stage builds on the previous one. Test each before moving on.
- Rigor: every piece of new logic in `gpui/perf` ships with `#[cfg(test)]` coverage in the
  same commit, written red-green (`/tdd`). `cargo test --workspace -j 4` stays green. Run
  the app only on the mock. Never touch the live herdr or its Sessions.

| # | Stage | Commit |
|---|---|---|
| 001 | App hooks: drag `--perf-out` JSON; no inactive-window throttle on perf runs | `feat(gpui): give the drag perf run a JSON report and unthrottle perf windows` |
| 002 | Harness core: paths, medians, gate (incl. `Steady`, `gated`), suites + checks, baselines, table | `feat(perf): add the perf harness's gate, suites and baselines logic` |
| 003 | Runner + CLI + scrubbing + `scripts/gpui-perf.ps1` | `feat(perf): run every mock perf baseline from one command` |
| 004 | Seed `gpui/results/baselines.json` from trunk runs; docs (README, latency probe procedure) | `perf(gpui): seed the perf baselines from trunk and document the harness` |
