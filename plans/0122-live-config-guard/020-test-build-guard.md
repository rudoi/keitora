# Stage 2 — test-build guard

- `keitora_tasks::live_guard`:
  - pure `check(var, override, temp, live_homes) -> Result<(), String>`;
  - `enforce` (aborts with message and backtrace while armed);
  - `allow_live_paths()` (disarm; a no-op without the feature);
  - armed under `cfg(any(test, feature = "live-path-guard"))`.
- Pure resolver forms: `user_config_path_from`, `keitora_home_from`, and the sidecar default.
  `user_config_path`, `resolve_sidecar_path`'s default and `keitora_home` call `enforce`.
  `ensure_windows_keitora_alias` enforces on its write path.
- `expand_tilde`: a leading `~/.keitora` component maps to `keitora_home()`.
- `keitora_tasks::test_env::EnvOverride`:
  - takes one process-wide mutex;
  - points the var at a fresh temp dir;
  - restores the previous value on drop.
  - It replaces `TEST_ENV_LOCK` and transfer.rs's `CONFIG_ENV_LOCK`/`ConfigHome`.
- Feature `live-path-guard` is enabled from the dev-deps of keitora-cli, keitora-core, backend-real,
  src-tauri and gpui/app. Disarm calls go in the CLI main, the src-tauri main, and gpui/app's
  live-home branch (through a backend-real re-export).
- Fix-up: run the workspace tests with both vars unset and fix every abort, by passing a path or
  using `EnvOverride`.
