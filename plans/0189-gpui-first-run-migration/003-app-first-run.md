# 003 — app first run

Goal: `shell::first_run`: `Sources::resolve(env, default_registry)`, `at_start` (phase A) and `finish_hooks`
(phase B), marker `first-run.json`, log `first-run.log`, `catch_unwind` per step, permissions on (absent
keys), prefs and preview carry-over through `StateFile::put_if_absent`. `main.rs` calls under
`cfg(feature = "main-identity")`.
Validation: the end-to-end assertions listed in the proposal; preview build no-op; a filtered
`--features main-identity` test run.
Commit: `feat(gpui): migrate the desktop app's data on the main identity's first start`.
