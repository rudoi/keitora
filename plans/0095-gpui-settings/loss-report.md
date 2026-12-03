# 0095 — loss check (light)

Compared: the first proposal (`e2a8f4a4`), refine cycle 1, the coordination with the
deps/agent-updates slice, refine cycle 2, and the stage files.

- **Preserved:** every React section and both dialogs (D1–D9) map to a stage (040–080); the
  ported test files are named per stage (010, 020, 020b); screenshots and parity (090); the
  quality pass and rebase (100).
- **Modified, justified:** the seam (D4) shrank to the settings calls plus `daemon_shutdown` and
  `reveal_daemon_log` (the deps slice owns the rest); `browse_for_herdr` became an app-side
  `FilePicker` (R11); deps state moved from the drawer to the rail's store and a shell controller
  (R8, C6); render caching narrowed to the drawer root (C7); the auto-check flag lives in the app's
  state file (R13).
- **Intentionally dropped / deferred:** the live terminal inside AgentUpdate (the flows task);
  real-backend settings and deps (the deps slice and later); onboarding's deps step.
- **Unintentionally dropped:** none found.
