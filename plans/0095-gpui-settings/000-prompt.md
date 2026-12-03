# 0095 — settings drawer: implementation entry point

Read first: `proposal.md` (its "Refine cycle 1 — binding revisions" section, and any later refine
section, overrides the earlier sections), then the stage file you are on. Also `/AGENTS.md`,
`gpui/dialogs.md`, `gpui/FRICTION.md`, `gpui/app/src/present.rs` (the eager-present contract stays
intact; the pane is fed only by `ByteStream::pump`).

## Branch

`llm/andrew/keitora/0095-gpui-settings` from the local trunk `gpui-poc`. Local only: never push, never
open a PR. The orchestrator lands it by fast-forward.

## Skipped stages

Fracture, Singletonize and Loss check are folded: the proposal plus these stage files are the
hardened documents (the 0096 pattern), and `loss-report.md` records the light loss check.

## Rules for every stage

- `/tdd`: red, then green, one slice at a time. New Rust logic ships with `#[cfg(test)]` coverage in
  the same commit. Every commit builds on its own.
- Builds and tests with `-j 4`. Before a build, check free space on D: (under 150 GB: delete this
  worktree's `target/debug/incremental` while no build runs).
- Tests run with `KEITORA_CONFIG_HOME` and `KEITORA_HOME` pointed at a fresh temp dir. Nothing writes
  under `%APPDATA%\keitora` or `%USERPROFILE%\.keitora`; nothing touches the live herdr.
- Placeholder names only (`proj`, `my-game`, `alpha`, `Alice`, `C:/Users/x/…`). No `#NNNN`, "Stage N"
  or `plans/` paths in code or commit messages. Conventional Commits, ending with
  `Co-Authored-By: Claude Opus 5.5 <noreply@anthropic.com>`.
- Real backend: every new call is `not_yet(..)`; Stop daemon goes through `stop_all_sessions`
  (already `no_private_server`). When the deps/agent-updates slice's plan appears
  (`plans/0116-gpui-deps-backend/` on its branch), match its call shapes.
- Update `WORKFLOW_STATE.json` at every stage transition and commit.

## Waiting on the deps/agent-updates slice

Its shapes-only commit (deps and agent-update calls, events, types, mock, real `not_yet`) lands on
`gpui-poc` first; this branch rebases onto it before 020b, 070 and the AgentUpdate half of 080. Until
then, build 010, 020, 030, 040, 050, 060 and the Daemon/Updates half of 080. Do not add those calls
or types here.

## Stages (sequential)

| # | File | Builds |
|---|---|---|
| 010 | `010-model-theme-settings.md` | model: `theme_mode.rs`, `settings.rs`, `dispatch_steps.rs` + ported tests |
| 020 | `020-model-deps-health-agents.md` | model: health, agent-update rules, `restart_outcome` (020b deps rules: after the slice's shapes) |
| 030 | `030-backend-seam.md` | the settings calls + `daemon_shutdown`, mock world, contract cases, real refusals |
| 040 | `040-theme-system.md` | `RailTheme` per key, `theme::apply`, caches by key, pane `set_theme`, state file, `--theme` |
| 050 | `050-drawer-shell.md` | drawer overlay, layer, focus, rail event, Appearance, Health, `--settings-demo` |
| 060 | `060-project-user-providers.md` | Project, User, provider groups, restart prompt, dispatch editor |
| 070 | `070-deps.md` | `DepsController`, Dependencies section, DepsUpgrade dialog, rail deps line, `FilePicker` |
| 080 | `080-daemon-updates-agents.md` | Daemon, Updates, Agent CLI updates sections, AgentUpdate dialog |
| 090 | `090-screenshots-parity.md` | screenshots dark/light/palette, `parity.md`, docs |
| 100 | `100-quality-land.md` | `/code-review high`, `/simplify`, rebase, full validation |
