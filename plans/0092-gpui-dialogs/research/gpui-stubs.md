# The GPUI stubs and backend (at gpui-poc)

- `UiStub` (`gpui/backend/src/backend.rs`): `Confirm(RemoveProject{key} | RestartDaemon |
  RestartToFinish)`, `AddProject`, `NewWorktree{key}`, `OpenSettings`, `TogglePerf`,
  `OpenShortcuts`, `Deps(String)`, `NewTask`. Mock records them (`Action::Stub`, `ActionKind::UiStub`;
  `fail_next(UiStub)` fakes a decline); the real backend's default returns Ok.
- Call sites (`gpui/app/src/rail.rs`): `run_action` NewWorktree; `remove_project` (confirm, then
  `remove_project`, success toast); `restart` (`RestartDaemon` from the offline card,
  `RestartToFinish` from the deps line when sessions are live); `add_project`. Tests asserting them:
  `rail_tests.rs` (project menu, ⊕, dock restart, declined restart, footer + add), mock tests.
- Close guard: `shell/close.rs::ask` → `window.prompt` (keep/stop/cancel); tests answer with
  `simulate_prompt_answer` and `native_label`.
- Backend has `remove_project`, `daemon_restart`, `deps_restart_to_finish`, `stop_all_sessions`,
  `worktrees()` (active project); lacks onboarding, legacy import, discovery, tracking, creation.
  `keitora-core` has `onboard`/`onboard_at`, `detect_legacy`, `migrate_legacy`,
  `discover_worktrees`, `set_worktrees`, `create_worktree` (only `onboard_at` takes a registry).
- Hosts: `FocusShell` (focus/board) and `RailView` (`--view rail`) roots; the toast layer is
  deferred at 1000. Demo flags live in `cli.rs`/`screenshot.rs` (`--toast-demo`, `--board-demo`).
