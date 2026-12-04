# 060 — Project, User, providers and the dispatch editor

**Goal.** The form sections and their saves (proposal "Project section", "User", "Providers",
"Dispatch-step editor", D7, R9, R12, R14, R17).

**Implementation.**
- `settings/form.rs`: the snapshot load (`get_settings` on open), per-section seeding, saves detached
  with toasts, the active key remembered (R9), per-section error (R12).
- `settings/project.rs`: read-only fields, Re-discover worktrees (the picker dialog), worktrees dir
  with the change warning, archive / retention days (`pos_int`), diff base select + text,
  Save project, commit-to-file box.
- `settings/user.rs`: default CLI buttons, Save user, Active project select, registered projects with
  inline remove confirm, Add project….
- `settings/provider.rs`: one group per provider, the autonomy toggle (`set_skip_permissions`), the
  shared restart prompt (`daemon_restart`).
- `settings/dispatch.rs`: the editor over `StepRows` (an `Input` per row, add/remove, drag via
  `on_drag`/`on_drop` with a drop line, Alt+Up/Down by `capture_action`).

**Tests.** Rig: seed from the mock, edit and save each section (recorded actions and payloads,
trimming), invalid days toast, remove confirm, default CLI disabled/pressed, autonomy → prompt →
restart, project switch while open re-seeds and toasts on edits, editor add/remove/move/drag and
the external reseed.

**Commit.** `feat(gpui): the settings drawer's project, user and provider sections`
