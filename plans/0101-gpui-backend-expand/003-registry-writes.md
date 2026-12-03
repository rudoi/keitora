# 003 — registry and worktree writes

**Goal.** The Tauri-free halves of `reorder_projects`, `set_active_project`, `onboard_project`,
`detect_legacy`, `migrate_legacy`, `remove_project` (`resolved_project_name`), `discover_worktrees`,
`set_worktrees`, `worktree_create`, and the change-event helpers, in `projects::registry` /
`projects::worktrees`. Commands keep their side effects in today's order.

**Implementation.** Refine decisions 1–6. Path-taking writers (`*_at`) for hermetic tests;
production forms pass `keitora_tasks::user_config_path()`. Lock only around load → change → save.
New pure `removed_worktrees(before, after)` keeps `before` order.

**Tests (red first).** `removed_worktrees`; `reorder_projects_at`; `set_active_at` (unknown key →
exact error string, file untouched); `register_at`; onboarding validation + name selection; event
helpers' names and order through a recording sink.

**Validation.** `cargo test -p keitora-core`; `cargo test -p keitora --lib`.

**Commit.** `refactor(core): move the registry and worktree writes into the backend core`
