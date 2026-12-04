# 002 — Harness core (pure, unit-tested)

**Goal:** everything that decides pass/fail is plain functions with tests.

- `path`: `lookup`/`value_at` with `name[k=v]` filters.
- `stats::median` (NaN-safe).
- `gate`: `judge` with `Better::{Lower, Higher, Steady}`, threshold 10%, unit floors.
- `suites`: the table (args, metrics with `unit`/`gated`/`budget`, checks, source);
  `Check::{True, Eq, Absent, AtLeast}` evaluated against a report.
- `baselines`: parse/value/set/machine fingerprint.
- `report`: rows, table, summary, exit decision.

**Validation:** `cargo test -p keitora-gpui-perf -j 4`.
