# 0119 — implementation entry point

Proposal: `proposal.md` (refine cycles 1 and 2 are binding).

One stage, test-first, because the three fixes share a seam (`UserConfig::try_update_at`) and the
`keitora-tasks` export list:

1. #121 — `set_project_worktrees_at` (read + write under one lock; deterministic and two-writer race
   tests; broken committed file never blocks) and the core's `set_worktrees` on it.
2. #119 — `keitora_tasks::registration_for` (shared check: existing key, configured worktree, moved,
   unavailable, case-insensitive collisions; 9 tests), used by the core's onboarding and the CLI's
   `config init` (checked before writing). Core regression test red first.
3. #120 — the core's onboarding checks, registers, activates and summarizes in one
   `try_update_at`; the `onboard_with` seam proves a failed summary saves nothing; the Tauri glue
   has no fallible step after activation.

Commit: `fix(core): ...`
