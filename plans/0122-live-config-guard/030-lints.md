# Stage 3 — lints

- `gpui/backend-real/clippy.toml`:
  - Drop the entries for removed functions.
  - Add `resolve_sidecar_path`, `status_db_path`, `hook_log_dir`, `hook_log_path`,
    `managed_keitora_bin_dir` and `resolve`.
  - Add core `set_worktrees` and `migrate_legacy`.
  - Add `dirs::{config_dir, data_local_dir, data_dir, home_dir}`, with scoped allows at real.rs:409
    and `LiveHomes::from_env`.
  - Check the clippy output for "does not refer to a reachable function".
- `LiveHomes` gains the GPUI `APP_ID` data folder, with a test.
