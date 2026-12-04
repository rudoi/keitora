# 020 — model: health, agent-update section rules, restart outcome (deps rules wait)

**Goal.** The section and dialog rules for Health, Agent CLI updates, AgentUpdate and the Daemon
restart, with React's tests ported. The deps rules over the deps/agent-updates slice's types are
**020b**, done once its shapes commit is on `gpui-poc`.

**Implementation (020).**
- `health.rs`: `group_findings`, `project_label`, `worktree_label`, `status_json`, `clock_text`,
  `age_text`. Port from `health.test.ts`.
- `agent_updates.rs`: `entry_status_line`, `install_kind_label`, `parse_check_hours`,
  `should_ask_to_stop`, `close_interrupts_run`, `interrupt_run_copy`, `stop_sessions_label`,
  `AgentUpdateStep` (without `RunPlan` until 020b; the running step carries the command and cwd as
  strings). Port from `agentUpdates.test.ts`.
- `recovery.rs`: `RESTART_FALLBACK` (120 s), `restart_outcome`. Port from `recovery.test.ts`.

**Implementation (020b, after the slice's shapes land).** `deps.rs`: `run_label`, `run_view`,
`is_below_floor`, `is_newer_protocol`, `settings_model`, `dialog_model`, `overwrite_install`,
`upgrade_confirm_copy`, the overwrite question's copy. Port the matching parts of `deps.test.ts`.

**Validation.** `cargo test -j 4 -p keitora-ui-model`; clippy on the crate.

**Commits.** `feat(gpui-model): the health, agent update and restart rules the settings drawer shows`;
`feat(gpui-model): the dependency section and upgrade dialog rules`
