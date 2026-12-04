# 003 — Runner, CLI, script

**Goal:** one command.

- `cli`: `--runs`, `--warmup`, `--only`, `--out`, `--update-baselines`, `--threshold`,
  `--timeout`, `--app`, `--list`, `--live scratch|isolated-patched`, `--herdr-patched-bin`.
  `--live` with `--update-baselines` needs `--only` naming only live suites.
- `main`: round-robin runs, per-run timeout + kill by handle, `KEITORA_REDUCED_MOTION`
  removed, checks, medians, confirmation re-runs, machine fingerprint, scrubbed
  `summary.json` and per-run copies under `target/gpui-perf/latest`, table, exit 0/1/2.
- `scripts/gpui-perf.ps1`: running-process guard, one build, run, `exit $LASTEXITCODE`.

**Validation:** unit tests for the CLI; `--list`; a `--runs 1 --only rail-drag` smoke.
