# 004 — Baselines and docs

- Full run on trunk HEAD with `--update-baselines` (N=5) → `gpui/results/baselines.json`,
  with `historical` values added where history measured the same thing; a drift table
  (trunk >10% worse than history) recorded in `baseline-drift.md`.
- A second plain run must PASS on the fresh baselines (shows the gate isn't flaky at N=5).
- `gpui/perf/README.md`: usage, suites, gate rules, baselines policy, safety, exit codes.
- `latency-probe.md`: the user's procedure for `KEITORA_LATENCY_PROBE` (never run by an agent).
