# 0110 GPUI CI parity: implementation entry point

Proposal: `plans/0110-gpui-ci-parity.md` (its "Revisions" section is binding and overrides the body).
Branch: `llm/andrew/keitora/0110-gpui-ci-parity`, off the local trunk `gpui-poc`. Local only: never
push, never trigger Actions.

Sequential stages, each validated before the next and committed on its own:

1. `001-ci-workflows.md` — `ci.yml` (Linux apt packages, GPUI feature steps), the new
   `gpui-release-check.yml`, and the two non-Windows dead-code fixes in `gpui/app`.
2. `002-ci-local.md` — `scripts/ci-local.ps1` (pinned actionlint, every Windows-runnable step, drift
   guard) and the docs (`gpui/perf/README.md` CI section, a `gpui/FRICTION.md` note).

Test rigor: actionlint clean on every workflow; each new cargo step run locally at `-j 4`; the root
`cargo test --workspace -j 4` green; the drift guard shown to fail on an edited workflow line. What
can't run here (macOS/Linux legs, the hosted image) is listed as owed, never claimed.
