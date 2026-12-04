# 0104 — implementation entry point

**Branch:** `llm/andrew/keitora/0104-gpui-flows` (from `gpui-poc`; stages 1-6 stay on `gpui-poc`'s base,
stage 7 rebases onto #103, per N16).
**Design:** `proposal.md` (later "Refine cycle" sections override earlier text) as fractured into
`seams-and-guard.md`, `transfer.md`, `drive.md`, `agent-updates.md`. Those four are the binding spec.

## Stages (sequential: each is tested and committed before the next)

| # | File | Commit |
|---|---|---|
| 1a | `001a-core-prereqs.md` | `refactor(core): move the transfer registry, codex env and process helpers into the backend core` |
| 1b | `001b-core-transfer.md` | `refactor(core): move the transfer protocol, import and handoff into the backend core` |
| 2 | `002-transfer-steps.md` | `refactor(core): expose the transfer as steps both hosts compose` |
| 3 | `003-drive-core.md` | `feat(core): move the drive views and actions into the backend core` |
| 4 | `004-update-pane-core.md` | `refactor(core): move the agent update pane run into the backend core` |
| 5 | `005-fake-and-guard.md` | `feat(gpui-backend): guard the flows to the sandbox and add its fake agents` |
| 6 | `006-real-flows.md` | `feat(gpui-backend): run the flows on the real backend over fakes, under one contract` |
| 7 | `007-sandbox-sessions.md` | `feat(gpui-backend): run the flows on the sandbox's own sessions` |
| 8 | `008-app-and-evidence.md` | `fix(gpui): inject the handoff once the restarted session is idle` + docs |

## Rules for every stage

- `/tdd`: red first, one slice at a time. New Rust logic ships with `#[cfg(test)]` coverage in the
  same commit (AGENTS.md).
- **Identical Tauri behaviour (P2):** moved tests move unchanged apart from import paths; error strings
  are moved byte for byte; Tauri's async bodies keep their structure. Stages 1a/1b record
  `cargo test -p keitora -p keitora-core --lib -- --list` counts before and after
  (baseline: `keitora` 1706, `keitora-core` 582); totals match apart from tests that moved between the
  two lists. Stages 2, 3 and 4 also record both counts in their commit bodies (tests moved or added named).
- **Before every build or test:** no `cl.exe`/`link.exe`/`UnrealBuildTool`, at least 10 GB free RAM,
  D: free ≥ 150 GB (else delete only this worktree's `target/debug/incremental`). `-j 4` always.
  `KEITORA_CONFIG_HOME` and `KEITORA_HOME` point at temp dirs. `%APPDATA%\keitora\keitora.toml`'s
  mtime is checked unchanged (baseline `2026-11-29T17:13:26.5934064Z`).
- **Never:** the live herdr server, `~/.claude`, `~/.codex`, `%USERPROFILE%\.keitora`,
  `%USERPROFILE%\.herdr`, `%APPDATA%\keitora`; a real update or a real agent CLI; any keitora-tasks
  method that resolves a default path or saves internally.
- **Commits:** Conventional Commits, no `#NNNN`/"Stage N"/plan paths in source or messages,
  placeholder names only, trailer `Co-Authored-By: Claude Opus 5.5 <noreply@anthropic.com>`.
  `cargo check` passes on every commit.
- **Per stage validation:** `cargo fmt --check`; `cargo clippy` on the touched crates with
  `-D warnings`; `cargo test -j 4` on the touched crates. The full suite runs in Testing.
- Update `WORKFLOW_STATE.json` (`implementation_progress`, `last_updated`) at each commit.
