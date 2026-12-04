# Stage 1 — explicit persistence

**keitora-tasks**
- Remove `UserConfig::save` and `UserConfig::update`.
- Make the `_by_root` mutators return `bool` and stop saving: `set_project_settings_by_root`,
  `set_worktree_diff_base_by_root`, `set_worktree_provider_state_by_root`.
- Delete `set_project_worktrees_by_root` in favour of `_in`.
- `set_skip_permissions` / `set_herdr_bin` become `_at(path, ..)`, taking the lock inside.
- Remove the `config_edit` process forms.
- `discovery`: `set_project_worktrees`, `create_worktree`, `repair_project_worktree_paths`,
  `persist_repaired_worktrees` and `effective_entries_for` take the registry path.
- `migration`: `migrate_legacy` and `migrate_legacy_inner` take the registry path.
- `resolve_in` takes the registry path; `resolve()` passes `user_config_path()?`.

**Callers**
- keitora-core: registry.rs (`onboard_with`, `migrate_legacy`, `remove_project` via
  `remove_project_at`) and worktrees.rs.
- src-tauri:
  - host.rs 543/608: drop the outer lock and use `update_at`.
  - host.rs 698/770/787/795/972.
  - transfer.rs `persist_worktree_cli_at`.
  - deps/mod.rs, agent_updates/commands.rs.
- CLI: main.rs 1546, and 1612 via `try_update_at`.

**Tests**
- Tests that set `KEITORA_CONFIG_HOME` only to catch hidden saves pass paths instead.
- New: each pure mutator saves nothing (the file is untouched after the call); `update_at` saves only
  when matched; `onboard_at`'s legacy branch writes the given registry.
