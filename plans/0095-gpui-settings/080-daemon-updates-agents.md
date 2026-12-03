# 080 — Daemon, Updates, Agent CLI updates, AgentUpdate dialog

**Goal.** The remaining sections and the AgentUpdate dialog (proposal "Daemon, Updates, Agent CLI
updates", "AgentUpdate dialog", D5, D6, R2, R8, R13, R15).

**Implementation.**
- Shell: the restart tracker (`restart_outcome`, `RESTART_FALLBACK`, toasts) shared by the drawer.
- `settings/daemon.rs`: reveal log, restart (restart confirm → tracker), stop with the inline
  confirm (`daemon_shutdown`; a refusal toasts).
- `settings/updates.rs`: version, auto-check toggle (`state.json` `"updates.auto_check"`), Check now,
  status line, install + notes, through the app's `UpdatesStore` only.
- `settings/agents.rs`: per-CLI lines, the hours input (`parse_check_hours`, saved on blur/Enter),
  check now, last checked.
- `dialog/agent_update.rs`: the step machine, ask on Windows with live sessions, stop then run,
  command/outcome panel, restart sessions, the inline interrupt confirm; opened by the agent update
  banner's `update` (replacing `UiStub::AgentUpdate`). `--dialog-demo agent-update`.

**Tests.** Restart success/failure/slow; stop confirm; auto-check writes the state file; hours
valid/invalid/unchanged; dialog steps (ask/stop/run/outcome/error/interrupt) with the mock; the
banner opens the dialog.

**Commit.** `feat(gpui): daemon, update and agent CLI sections and the agent update dialog`
