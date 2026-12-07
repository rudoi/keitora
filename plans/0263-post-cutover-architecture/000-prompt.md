# 0263 implementation prompt

Branch `llm/andrew/keitora/0263-post-cutover-architecture` (no upstream until Staging). Proposal:
`plans/0263-post-cutover-architecture.md`. Design: `00-overview.md` and the four workstream docs,
which are authoritative where they differ from the proposal. Loss report: `loss-report.md`.

## Stages

| Stage | File | Doc | Gate |
|---|---|---|---|
| 001 | `001-hook-recorder.md` | `04-hook-recorder.md` | none |
| 002 | `002-run-settings.md` | `01-run-settings.md` | none (rebase over #240's `resume_concurrency` default if it has landed) |
| 003 | `003-lifecycle-tests.md` | `02-lifecycle-tests.md` | #240 on `main`; rebase first |
| 004 | `004-app-model.md` | `03-app-model.md` | #242 on `main`; rebase first |

Sequential: each stage is green (build, tests, clippy) before the next starts. Inside a stage, each
step of the doc's change list is its own commit, and each commit builds and passes the touched crates'
tests.

## Test rigor

- New logic ships with `#[cfg(test)]` coverage in the same commit (AGENTS.md).
- Per commit: `cargo test -p <touched crates>` and `cargo clippy -p <touched crates> --all-targets -- -D warnings`.
- Per stage end: `cargo test --workspace` and `cargo clippy --workspace --all-targets -- -D warnings`.
- Environment for every cargo run: `TMP`/`TEMP` set to a scratch folder on D:, every `HERDR_*`
  variable unset. Tests never contact a running herdr or write the user's real registry or homes.
- No native CI jobs are added; Stage 003 proves Linux runs with WSL or the Linux CI job.

## Commit rules

Conventional Commits, `type(scope): description`, ending with the configured `Co-Authored-By`
trailer. No plan or task identifiers in code or commit messages; placeholder names only. The
pre-commit hook runs a check build and a denylist scan; fix what it reports, never skip it.
