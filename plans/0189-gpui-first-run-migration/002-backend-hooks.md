# 002 — hook rewrite

Goal: `hooks::rewrite_all(home, live)`: refuses unless `home.hook_policy()` is `RealProjects`; for every
worktree of every registered project, the desktop writer's replace with the binary from `bin_sources`;
the global Antigravity file with `resolve_global_keitora_bin`. `Launch::home`.
Validation: temp registry with Tauri-written hooks naming a gone binary; rewritten, foreign entries kept,
missing folders not created, non-real homes refused.
Commit: `feat(gpui-backend): rewrite every worktree's agent hooks for the app's own CLI`.
