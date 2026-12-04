# 001 — explicit-path core forms

**Goal.** RealBackend can stay off process globals (R1, R2).

**Implementation.** In `keitora-core::projects`: `worktrees::worktrees_in_with(sessions, &UserConfig, Option<ProjectConfig>)`; `registry::remove_project_at(registry, key) -> resolved name` (write lock around `keitora_tasks::remove_project_from_registry_at`); `registry::active_summary(&UserConfig)` (named by key); `open::resolve_worktree_dir_in(&UserConfig, key, worktree)`; public `open::spawn_shell_with(dir, envs)`. Production forms delegate to these; behaviour unchanged.

**Tests.** default_cli from the given registry, not the process one; remove_at drops the key and reports the resolved name, unknown key leaves the file; active_summary named by key / None without active; resolve_in rejects unknown project/worktree.

**Commit.** `feat(core): add registry-taking forms for a host with its own registry`
