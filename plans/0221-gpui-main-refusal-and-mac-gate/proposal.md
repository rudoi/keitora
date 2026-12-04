# 0221 — the main build's `--live` refusal, and trunk's macOS/Linux cross-check

## 1. The `--live` sign-off refusal names the Preview's switch under Main

`choose_live_projects` refused with "launch the installed app (for the preview, with "Use my
real projects" on in Settings)". The installed Keitora's own build has no such switch.

- **The backend:** its refusal now names only the environment's route
  (`KEITORA_GPUI_LIVE_HOME=signed-off`) and starts with `launch::SIGNOFF_REFUSED`.
- **The app:** `real_projects::refusal(build, e)` adds the Preview's Settings switch to that
  refusal in the preview build only. Any other refusal passes unchanged. `main` prints a
  refused `live` through it.
- **Tested:** the preview's refusal names the switch; the main build's names neither the
  switch nor the preview; other errors are untouched.

## 2. Trunk's macOS and Linux cross-checks were red

`RealBackend::settle_background_reads` was `#[cfg(test)]`, but both callers are
Windows-only tests (`sessions::tests`' `#[cfg(windows)]` test, and `tasks_tests`'
`#[cfg(windows)] mod real_projects`). So it was dead code in the macOS and Linux lib-test
builds. It's now `#[cfg(all(test, windows))]`.

## Verify

- **Tests:** backend-real `launch::`, keitora-gpui `real_projects`.
- **Clippy:** the workspace, plus keitora-gpui with `perf,screenshot` and with
  `main-identity`.
- **Cross-checks:** `scripts/cross-check.ps1 -Target macos -Clippy` and
  `-Target linux -Clippy`.
- **The full workspace suite,** once, as land prep.
