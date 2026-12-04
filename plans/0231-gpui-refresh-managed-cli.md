# 0231 — Main identity: refresh the managed keitora CLI copy

At cutover the GPUI app, built with `main-identity`, replaces the Tauri app in place
(`%LOCALAPPDATA%\Keitora`, ADR 0002). The installer keeps that folder's `bin\`. On Windows the
Tauri app mirrors its bundled `keitora-cli.exe` there as `bin\keitora.exe` and puts that folder first
on the PATH of the panes it spawns (only there: it never edits the user's PATH; a user may have
added the folder by hand). Nothing in the GPUI app rewrites that copy, so after the cutover a PATH
that lists it keeps running the Tauri app's old CLI.

## What Tauri does

- `keitora_core::hooks::cli_install::refresh_managed_copy_if_stale(on_path, managed, bundled)`
  replaces the managed copy only when the `keitora` resolved on PATH *is* that copy
  (`same_file_name`, case-insensitive on Windows), the bundled CLI isn't the copy itself, and
  the copy is stale (`mirror_is_stale`: length or modified time differ). Its answer is
  `NotManaged` / `Fresh` / `Refreshed` / `Failed`.
- The copy is `keitora_tasks::mirror_file`. It copies to a unique sibling temp file that carries
  the source's mtime, then renames it over the target. If that rename fails (Windows won't
  replace a running exe, but it does let one be renamed), it renames the old copy aside to
  `keitora.exe.old-<pid>-<seq>-<nanos>`, renames the temp file in, and deletes the aside copy
  best-effort. If any step fails it puts the old copy back and removes the temp file. Aside
  copies older than five minutes are swept on the next call. It only ever writes inside the
  target's own folder.
- `src-tauri/src/host.rs::refresh_managed_cli` (Windows only, `REFRESHES_MANAGED_COPY`) runs
  at startup, and also as `Remedy::RefreshCli`.
- `src-tauri/src/health/driver.rs::real_version` builds `PathCli`: PATH's version, the bundled
  CLI's version (kept once found), `managed_stale`, and `refreshable` (PATH's `keitora` is the
  managed copy). It re-probes every 10 minutes, off the pipeline thread.
  `keitora_core::health::version_skew` attaches `Remedy::RefreshCli` when the copy is stale, or
  older than the bundled CLI, and refreshable. A newer one is reported (Info) and never touched.

## What the GPUI app has

- `gpui/backend-real/src/health.rs`: the same `evaluate` and reconciler, with
  `path_cli: None`. `Remedy::RefreshCli` is refused on every home (`NOT_REPAIRED_CLI`).
- `cli_notice.rs`: the preview never copies to the managed folder. That folder belongs to the
  installed Keitora, and a second writer would leave it stale.
- The bundle ships the CLI beside the app as `keitora-cli.exe` (`plan::CLI_BUNDLED`), found
  through `hooks::shipped_cli()` (never in a dev or translocated build).

## Changes

1. **`gpui/backend-real/src/managed_cli.rs`** (new):
   - `managed_dir(main, windows, var)`: the managed copy's folder,
     `<LOCALAPPDATA>\<brand app name>\bin` (the main identity's install folder,
     `%LOCALAPPDATA%\Keitora\bin`, the same folder as Tauri's `keitora_tasks::managed_keitora_bin_dir`).
     It is `None` for the preview, off Windows, when `LOCALAPPDATA` is unset or relative, and on a
     throwaway data folder (`KEITORA_GPUI_DATA_DIR`). The environment is passed in, as in
     `shell::identity::data_dir`, so tests use temp folders.
   - `probe(on_path, bundled, managed, version)`: the `PathCli`, ported from Tauri's
     `real_version`, with `--version` passed in.
   - `refresh(on_path, managed_dir, bundled)`: Tauri's `refresh_managed_copy_if_stale` (and so
     `mirror_file`), behind two more checks. The target must be `<managed_dir>\keitora.exe`. The
     folder must not be a symlink or junction, so the temp file, the aside copy and the sweep stay
     inside the resolved folder.
   - `CliParts`: the folder, the PATH and bundled lookups, the version runner, how the probe
     is spawned, and its period (10 min). `CliParts::production()` is `Some` only for a
     main-identity Windows build that ships its CLI.
2. **`health.rs`**: `HealthParts` gains `cli: Option<CliParts>`. On real projects, when it is
   set, the monitor keeps a probe (re-run every period off the worker, and right after a refresh)
   and passes its answer as `path_cli`. The gate lets `Remedy::RefreshCli` through only on real
   projects and only when this build owns the copy (`cli` set). A sandbox and read-only live data
   still refuse it. The repair runs `managed_cli::refresh` and logs the outcome.
3. **Preview decision:** the preview gets no repair and no probe. Its `CliParts` is `None`,
   and its PATH `keitora` is the Tauri app's copy (`cli_notice.rs`). Its own install folder is
   never put on PATH, and the brand table gives it no managed folder. So its health inputs stay
   as they are today.
4. **Startup:** no separate startup refresh. The monitor's first evaluation runs on the baseline
   tick, and the version probe's first answer arrives just after it, so the repair runs at the
   next evaluation (30 s). Tauri's pane-spawn mirror (`windows_keitora_bin_dir`) is not ported here.
   The GPUI panes don't prepend that folder to PATH (0233 ports both).

## Tests (`managed_cli.rs`, `health_tests.rs`)

All on temp folders, with plain test files as the CLI bytes and a fake `--version`. No process
runs and no system binary is copied.
- the copy succeeds into an empty managed folder that is on PATH; no temp or aside files remain;
- an existing older copy is replaced, and a second pass answers `Fresh`;
- a locked target (a temp file held open without delete sharing): `Failed`, the old bytes kept,
  no temp file left (Windows only);
- a `keitora` on PATH that isn't the managed copy, or a target outside the managed folder, is
  never touched, and neither is a folder that is a junction (Windows);
- `managed_dir`: main vs preview, Windows vs not, `LOCALAPPDATA` missing or relative, a sandbox
  data folder;
- `probe` + `version_skew`: stale or older copy → the fix is offered; equal and fresh → no
  finding; newer → Info, no fix; PATH's `keitora` not the managed copy → reported, no fix;
- the gate: `RefreshCli` passes only on real projects with `cli` set;
- the monitor on a live-shaped temp home with fake `CliParts`: the stale copy is reported, the
  repair replaces it, and the finding clears.

## Decisions for the human

- The preview gets no repair (see Changes 3).
- A fresh GPUI install with no Tauri history has no managed copy. This task refreshes an existing
  copy; it doesn't create one or touch any PATH (0233 mirrors it for the panes, as Tauri does).
- The managed folder comes from `LOCALAPPDATA` (as the app's data folder does), not from the
  known-folder API that Tauri's `dirs::data_local_dir` reads. The two match unless that variable is
  overridden.

## Implementation notes

- A read-only copy can't stand in for a running exe in a test. `std::fs::rename` replaces a
  read-only target directly, so the mirror's move-aside path never runs. The locked-target test
  holds a plain temp file open without write or delete sharing instead. The refresh then fails
  cleanly (old bytes kept, no temp file left) and goes through once the handle is dropped. The
  move-aside and sweep paths stay covered by `keitora_tasks`' own mirror tests.
- A failed refresh (say, a copy held open) leaves the finding active. The reconciler runs a
  remedy when a finding appears, so the refresh is tried again the next time the finding comes
  back (after a restart, or after it clears and the copy goes stale again).

## Validation (2026-12-02, land prep, rebased onto 57ffac37)

All at `-j 2`, each run gated on a quiet minute: `cargo fmt --check`; workspace clippy
`--all-targets`; clippy on `keitora-gpui` with `perf,screenshot` and with `main-identity`; the
main-identity filtered backend-real (30: `managed_cli`, `health`) and model (26: `brand`) tests;
`cargo test -p keitora` (1291, 12 ignored); `cargo test --workspace --exclude keitora` (6404,
5 ignored), which includes `keitora-ui-backend-real` (698 lib) and `keitora-ui-model`. No
failures, and no known flake showed up.
