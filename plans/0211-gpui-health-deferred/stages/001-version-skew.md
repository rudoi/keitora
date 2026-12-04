# 001: version_skew

## Goal
The Main build on a live home reports `version_skew` as Tauri does when the `keitora` on PATH isn't the CLI the app ships.
It reports only and never refreshes. Inputs are all on trunk.

## Implementation (proposal: scope 1, Q5)
- **Core move.** `default_link_path` (`src-tauri/src/cli_install.rs:11`) moves into `crates/keitora-core/src/hooks/cli_install.rs`.
  `src-tauri/src/cli_install.rs` keeps re-exporting it; Tauri behaviour is unchanged.
- **The probe.** A pure builder in `be/health.rs`: `path_cli(on_path, shipped, version_of, managed) -> Option<PathCli>`,
  mirroring `real_version` (`src-tauri/src/health/driver.rs:425-456`):
  - `path` = `LivePaths.on_path`;
  - `version` and `bundled_version` through `keitora_core::deps::binary_version(&RealProc, ..)`, with the bundled one kept
    once found;
  - `dev_build` = `exe_is_untrusted_for_bundled_cli(path)`;
  - `managed_stale` = PATH's file is the managed path, the shipped CLI isn't, and `mirror_is_stale(shipped, managed)`;
  - `refreshable` = `false`, always.
- **Off the worker.**
  - `HealthParts` gains `version: Arc<dyn Fn() -> Option<PathCli> + Send + Sync>`, `version_every: Duration` (10 min) and
    `spawn: Arc<dyn Fn(Box<dyn FnOnce() + Send>) + Send + Sync>`.
  - A `VersionProbe` like Tauri's (`driver.rs:101-130`): due check, a running flag, and its last answer in a mutex.
  - `production()` wires the real lookup; `parts()` in tests injects a fake and a synchronous spawn.
- **Scope.** The probe polls and `path_cli` is filled only when `IS_MAIN` and the home isn't a sandbox. Pass that in as a
  `HealthParts` flag so tests can flip it. Elsewhere `path_cli` stays `None`.
- `decide` already refuses `RefreshCli` everywhere; with `refreshable: false` no remedy reaches it.

## Tests
- The builder: older warns, newer is info, equal says nothing, a dev build says nothing, a stale managed copy warns. The
  message is core's, with no `(not repaired` suffix, and `remedy` is `None`.
- The probe runs through the injected spawn, once per `version_every`, never twice at once, and its answer is read on the
  next evaluation.
- A sandbox monitor and a Preview-flagged monitor never call the probe.
- Core: the moved `default_link_path` keeps Tauri's tests green.
