# 0241 — Implementation entry point

Proposal (binding design, read it first): `plans/0241-bind-before-early-exit-watch.md`.
Branch: `llm/<user>/keitora/0241-bind-before-early-exit-watch`.

## Stages (sequential: each builds, tests and commits before the next starts)

| # | File | What | Crates |
|---|---|---|---|
| 001 | `001-started-reads.md` | `SessionMap::started_get` / `started_all`, and every reader marked **Change** in the proposal's §2 table switched to them | `keitora-live` |
| 002 | `002-bind-on-seen.md` | bind on seen inside the launch loop, inline watch, unbind + fallback; fake-host additions; module doc | `keitora-live` |
| 003 | `003-focus-reattach.md` | `TerminalSource::launch_pending`, `PaneSource` impl, `stream_ended` re-opens while the launch is pending | `keitora-terminal`, `keitora-surfaces`, `keitora-app` |

Stage 001 changes nothing visible on its own, because nothing is bound while pending yet. It
goes first so stage 002 never opens a window where readers see a half-launched lane. Stage 003
depends on 002 only for its end-to-end meaning, and its tests stand alone.

Measurement (`session-start-scale-home` re-baseline) is part of the Testing stage, not a commit
stage here.

## Rules for every stage

- Tests ship in the same commit as the logic (`#[cfg(test)]`). Untested new logic is not done.
- Run the touched crates' tests: `cargo test -p <crate>`. Run `cargo clippy -p <crate>
  --all-targets -- -D warnings` before committing. The full workspace suite runs in Testing.
- Environment for every cargo run: `TMP`/`TEMP` = `Q:/scratch/0241-tmp`. Unset every `HERDR_*`
  variable (the shell sits in a live herdr pane). Never start, stop or talk to a real herdr; the
  `sessions` tests use the fake host.
- No task numbers, stage names or plan paths in code or commit messages (`AGENTS.md`). Use
  placeholder names only (`proj`, `alpha`, `wt`).
- Commit messages are plain Conventional Commits and end with
  `Co-Authored-By: Claude Opus 5.5 <noreply@anthropic.com>`. The pre-commit hook runs cargo
  check, so let it finish.
- Never kill keitora or herdr processes by image name.
