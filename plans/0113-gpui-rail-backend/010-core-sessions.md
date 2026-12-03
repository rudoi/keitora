# Stage 1 — core session reads

- `crates/keitora-core/src/projects/sessions.rs`:
  - `Reconciled { sessions, unconfigured }`.
  - `reconciled_sessions_in(local, views: Option<&HashMap<String, StatusSession>>, project,
    config)`: the src-tauri body without the log.
  - `HookRows`: a `SessionSource` with no herdr link. `sessions` returns
    `reconciled_sessions_in(.., None, ..)`; `terminated_keys` is empty.
- src-tauri `tasks::reconciled_sessions_in` wraps it, adapting `ProjectViews` and keeping
  the debug log.
- Tests in core:
  - rows as written are stale with no views;
  - `Some(empty)` views read offline;
  - unconfigured rows are dropped and listed;
  - rows are stamped with the project;
  - drivers come from drives.
