# Stage 030 — Windows runner I/O: Defender + Dev Drive (lever D)

## Goal
Cut Windows file/process I/O cost (compile + git-heavy tests) with a Defender exclusion and a ReFS Dev
Drive for `target/` and `TEMP`. Fail-soft: if anything is unavailable, fall back to plain disk.

## Implementation (`.github/workflows/ci.yml`, `rust-os` job, `if: runner.os == 'Windows'`)

**Split for PR 1:**
- **Defender exclusion — IN PR 1.** Low-risk, fail-soft, no cache interaction. Add one Windows-gated
  `pwsh` step after checkout: `Add-MpPreference -ExclusionPath` for `$env:GITHUB_WORKSPACE`,
  `$env:RUNNER_TEMP`, `$HOME\.cargo`, `$HOME\.rustup`; `-ExclusionProcess` for
  `cargo.exe rustc.exe link.exe git.exe`. Wrap in `try/catch`, log and continue on any failure (the
  cmdlet may be absent or need admin). If the PR shows it changed nothing, drop it before merge.
- **Dev Drive — DEFERRED.** The VHDX create/mount/format plus moving `CARGO_TARGET_DIR`/`TEMP` and
  keeping the cache paths coherent is complex and unmeasurable locally. Hold until PR 1's numbers show
  compile/IO is still a bottleneck. Design kept below.

Deferred Dev Drive design:
1. Dev Drive: `New-VHD` → `Mount-VHD` → `Initialize-Disk` → `New-Partition` →
   `Format-Volume -DevDrive` (ReFS). On any failure, skip and leave defaults.
   On success, export to `$GITHUB_ENV`: `CARGO_TARGET_DIR=<drive>\target`, `TEMP`/`TMP=<drive>\t`.
2. **Cache coherence**: `setup-rust`/`save-rust-cache` cache `target` (relative). If `CARGO_TARGET_DIR`
   moves off the workspace, pass the target dir into the cache actions via a new optional input,
   defaulting to `target`. Keep macOS/Linux unchanged.

## Validation
- `actionlint` clean; the step is Windows-gated so macOS/Linux runs are unaffected.
- Can't measure locally — the PR's Windows CI run is the measurement. In the PR, compare the step log:
  was Defender active (did the exclusion do anything)? did the Dev Drive mount? Keep each half only if
  the next run shows it paid off; otherwise drop it before merge.

## Commit
`ci(windows): put target and temp on a Dev Drive and exclude them from Defender`
