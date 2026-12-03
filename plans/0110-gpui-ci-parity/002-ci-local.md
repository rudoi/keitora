# Stage: local CI dry run + docs

**Goal:** `pwsh scripts/ci-local.ps1` reproduces every Windows-runnable workflow step on this machine.

**Prerequisites:** stage 001 committed (the drift guard checks against it).

**Implementation:** `scripts/ci-local.ps1` per the proposal: `-Jobs` (default 4), `-Only`, `-Skip`,
`-List`, `-PerfSmoke`; pinned actionlint 1.7.12 with SHA-256 verification into
`target/ci-local/tools/`; output to `Out-Host` so only exit codes decide; drift guard over whole `run:`
lines of every workflow and local composite action. Docs: `gpui/perf/README.md` "CI" section;
`gpui/FRICTION.md` "CI parity" entry (what was verified locally, what is owed).

**Validation:** full `ci-local.ps1` run green (`-PerfSmoke` once, mock suites only, throwaway
baselines); drift guard fails on an edited workflow line; `-List` and an unknown job name behave.

**Commit:** `ci(local): dry-run the Windows CI steps and actionlint before pushing`
