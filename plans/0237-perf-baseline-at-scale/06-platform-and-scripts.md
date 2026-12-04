# 06 — Platforms, orchestration scripts, workspace

## Purpose

Keep every new interface cross-platform and the orchestration scripts portable, so the suites
build and run on Windows, macOS and Linux even where baseline numbers are owed.

## Context it depends on

- Source proposal: [../0237-perf-baseline-at-scale.md](../0237-perf-baseline-at-scale.md) (Goal paragraph on cross-platform; section "8. Orchestration scripts and platforms"; Risks).
- Index and global decisions: [00-index.md](00-index.md).
- Consumers of these rules: [01-baseline-ab.md](01-baseline-ab.md), [03-scale-home.md](03-scale-home.md), [04-counters-and-tracing.md](04-counters-and-tracing.md), [05-load-track.md](05-load-track.md).

## Design

**Cross-platform is a hard rule.** Every new interface (load generator, scheduling policy,
process metrics, tracing) is one Rust API with Windows, macOS and Linux backends; anything one OS
can't do reports `Unsupported` and degrades, never fails. Windows-only metrics never enter the
gate.

Scripts:
- `scripts/perf.ps1`, `scripts/test-home.ps1` and `scripts/live-snapshot.ps1` stay PowerShell
  (pwsh runs on all three OSes).
- `perf.ps1` drops the hard-coded `.exe` suffix and `-j 4` (resolve the binary per OS; default
  job count).
- `live-snapshot.ps1` uses `Win32_Process` CIM and stays Windows-only; on macOS/Linux the in-app
  live-server guard is the only check, and the README says so.

Rust and workspace:
- Everything new in Rust (`keitora-loadgen`, `keitora-probe-counters`, process metrics, the scale
  world) builds on all three, checked with `scripts/cross-check.ps1`; `crates/keitora-probe-counters`
  and `tools/keitora-loadgen` both join the workspace `members`.
- Perf *gating* in CI is out: hosted runners have no GPU; perf numbers stay local, as today. Type-checking the perf and tracy feature sets on the macOS and Linux CI legs is in (see "CI type-check of the feature-gated code" below).

### Verified starting state (scripts as they are today)

- `scripts/perf.ps1`: the guard is `Get-Process -Name 'keitora-harness'`; the build is
  `cargo build --release -j 4 -p keitora-harness -p keitora-perf --features keitora-harness/perf`;
  the runner is `target/release/keitora-perf.exe`. It always builds and runs from `target/` under the
  repo root (it does not read `CARGO_TARGET_DIR`; leave that as is).
- `scripts/test-home.ps1`: also hard-codes `.exe` (`keitora-app.exe`, `keitora-harness.exe`,
  `herdr\keitora-herdr.exe`, a `debug\...` path) and `-j 4` on three cargo calls. The scale-home
  suites ([03-scale-home.md](03-scale-home.md)) run through it, so it needs the same two fixes.
- `scripts/live-snapshot.ps1`: `Get-CimInstance Win32_Process`, `%APPDATA%`, `%LOCALAPPDATA%`; no
  change beyond the header comment ("Windows only").
- `scripts/cross-check.ps1 -Target macos|linux [-Clippy] [-Jobs N]`: runs
  `cargo check|clippy -j <Jobs> --target <triple> --workspace --all-targets` (clippy adds
  `-- -D warnings`) for `aarch64-apple-darwin` or `x86_64-unknown-linux-gnu`, with stand-in C
  compilers. It passes **no `--features`**, so code behind `keitora-harness/perf` (which enables
  `keitora-app/perf` and, through it, `keitora-probe-counters/enabled`) or `keitora-harness/tracy`
  is not type-checked for macOS/Linux today. CI does not cover
  it either: the all-features lint and test steps in `.github/workflows/ci.yml` run on Windows only
  (`runner.os == 'Windows'`), and the other OSes lint the default features. Most of the new
  cross-platform code (counters, process metrics, scheduling, loadgen backends) sits behind
  exactly those features, so this gap decides whether the hard rule is enforced.
- Workspace `members` (root `Cargo.toml`): `tools/keitora-perf`, `keitora-harness`,
  `keitora-fake-agents`, `keitora-test-home`, `keitora-probe` and `keitora-bundle` are already
  members; `crates/keitora-probe-counters` and `tools/keitora-loadgen` are not yet, and both are
  added to `members` by this task.

### Exact `scripts/perf.ps1` changes

1. Resolve the executable suffix once, valid in pwsh and Windows PowerShell 5.1 (`$IsWindows` does
   not exist in 5.1): `$exe = if ($env:OS -eq 'Windows_NT') { '.exe' } else { '' }`.
2. The runner path becomes `Join-Path $root "target/release/keitora-perf$exe"`.
3. The build line drops `-j 4` and adds the loadgen ([05-load-track.md](05-load-track.md)):
   `cargo build --release -p keitora-harness -p keitora-perf -p keitora-loadgen --features keitora-harness/perf`
   (cargo's default job count). When the passed arguments contain `--churn`, it also adds
   `-p keitora-test-home` (the churn generator [03-scale-home.md](03-scale-home.md) spawns is that
   binary, found beside `keitora-perf`).
4. The running-harness guard stays on every OS with the same
   `Get-Process -Name 'keitora-harness'` (pwsh matches the process name without a suffix on all
   three; `keitora-harness` is exactly 15 characters, the Linux `comm` limit, so it is not
   truncated; `keitora-loadgen` is also 15, and a longer new binary name would break a `-Name`
   match on Linux). Only the comment changes: on Windows the reason is that a running exe cannot be
   replaced; elsewhere a stray instance still skews the numbers.
5. **Live-snapshot bracket for every `--live` run (Windows only).** When the passed arguments
   contain `--live <anything>` (or `--live=<anything>`: `scale-home`, `isolated-patched`, and so the
   isolated redraw loaded suite and the isolated-patched A/B or re-baseline runs) and
   `$env:OS -eq 'Windows_NT'`, after the build and before the run the script: creates a folder
   under `$env:TEMP` (the snapshots hold real paths);
   runs `pwsh scripts/live-snapshot.ps1 -Out <dir>/before.json` in the user's own environment
   (it fails when the before snapshot holds no live herdr server, per the script's `-Compare`
   rules; that is a stop with the script's message, not a skip); sets
   `$env:KEITORA_PERF_BRACKETED = '1'` (the only place that sets it; `keitora-perf` refuses a
   `--live scale-home` run on Windows without it); runs `keitora-perf`; in a `finally` removes the variable,
   takes `after.json` and runs `-Compare <dir>/before.json <dir>/after.json`. A non-zero compare
   fails the invocation (exit 1, naming the compare's findings) even when `keitora-perf` passed; a
   `keitora-perf` failure keeps its own code. One bracket per `perf.ps1` invocation. On macOS and
   Linux the script takes no snapshot and sets no variable: a scale-home run there needs the user's
   explicit `--allow-unguarded-live` ([03-scale-home.md](03-scale-home.md)), which the script passes
   through unchanged. Runs without `--live` (the default mock suites, `--load` runs on the mock) are
   not bracketed. The bracket is the same for all three live shapes because each starts an isolated
   herdr beside the user's real one: `--live scale-home` ([03](03-scale-home.md)), `--live
   isolated-patched` (the existing isolated suite) and `--live isolated-patched` with `--load`
   ([05](05-load-track.md), the redraw suite).
6. `perf.ps1` does not start `keitora-loadgen`; `keitora-perf` owns the loadgen's lifetime
   ([05-load-track.md](05-load-track.md)), so no second guard is added.

`scripts/test-home.ps1` gets the same treatment: one `$exe` suffix variable applied to `$exeName`
and `$bundled` (`herdr` + `keitora-herdr$exe`, built with `Join-Path` segments instead of
backslashes, and `debug` the same way), and `-j 4` removed from the three cargo calls. The
`%LOCALAPPDATA%` home-guard entry is already conditional (`if ($env:LOCALAPPDATA)`) and stays.

### Exact `scripts/cross-check.ps1` change

Add `[string]$Features = ''` (for example
`-Features 'keitora-harness/perf,keitora-harness/screenshot'`), appended as
`'--features', $Features` to `$cargoArgs` when set. Nothing else changes. The existing `perf`
feature names `windows-sys` features only, so the first implementation step is to run it and
confirm it resolves for the macOS and Linux targets; if cargo refuses, split the feature set so
the cross-platform parts (`keitora-probe-counters/enabled`, `tracy`, process metrics) sit behind a feature that
names no Windows-only dependency.

Each new crate or feature must pass, before it is called done (clippy implies the plain check):

```powershell
pwsh scripts/cross-check.ps1 -Target macos -Clippy
pwsh scripts/cross-check.ps1 -Target linux -Clippy
pwsh scripts/cross-check.ps1 -Target macos -Clippy -Features 'keitora-harness/perf,keitora-harness/screenshot'
pwsh scripts/cross-check.ps1 -Target linux -Clippy -Features 'keitora-harness/perf,keitora-harness/screenshot'
pwsh scripts/cross-check.ps1 -Target macos -Clippy -Features 'keitora-harness/perf,keitora-harness/tracy'
pwsh scripts/cross-check.ps1 -Target linux -Clippy -Features 'keitora-harness/perf,keitora-harness/tracy'
```

These three feature sets are **the** cross-check scope for this task, and [02-scale-mock.md](02-scale-mock.md),
[03-scale-home.md](03-scale-home.md), [04-counters-and-tracing.md](04-counters-and-tracing.md) and
[05-load-track.md](05-load-track.md) all refer to them rather than restating a list: plain (default
features), `keitora-harness/perf,keitora-harness/screenshot`, and `keitora-harness/perf,keitora-harness/tracy`.
`keitora-harness/perf` forwards to `keitora-app/perf`, which turns on `keitora-probe-counters/enabled`
and the process metrics; `keitora-harness/tracy` forwards to `keitora-app/tracy`
([04](04-counters-and-tracing.md) owns the feature graph; if a name there changes, change it here). `keitora-loadgen`, `keitora-probe-counters` and `keitora-test-home` (churn, scale world) are covered by the first pair, since
`--workspace --all-targets` includes every member once it is listed in `members`. The
cross-check only type-checks: it shows the code compiles for macOS and Linux, not that the
backends behave (that is what the owed numbers are for). A Windows-only metric must compile out
cleanly there (a `#[cfg(windows)]` backend plus an `Unsupported` fallback).

### Exact README wording (`tools/keitora-perf/README.md`)

- Intro commands and the "Run it from the repo root" paragraph: the script runs under pwsh on
  Windows, macOS and Linux, resolves the binary per OS (`keitora-perf`, with `.exe` on Windows
  only), builds with cargo's default job count, and refuses to start while a `keitora-harness`
  process runs ("Windows can't replace a running exe, and elsewhere a stray instance skews the
  numbers"). Replace the quoted build command with the one in step 3 and
  `target/release/keitora-perf.exe` with `target/release/keitora-perf` (`.exe` on Windows).
- Add a "Platforms" section after "CI": "The suites build on Windows, macOS and Linux
  (`scripts/cross-check.ps1` type-checks both from Windows, also with the perf features).
  Baseline numbers exist for Windows only; macOS and Linux numbers are owed until someone runs
  the suites there. Metrics only one OS can measure are reported as unsupported elsewhere and are
  never gated. `scripts/live-snapshot.ps1` is Windows-only (it reads `Win32_Process` through CIM):
  on macOS and Linux there is no before/after snapshot, and the app's own live-server guard is the
  only check that a run left the live herdr untouched."
- "Before and after every live run": prefix the `live-snapshot` step with "On Windows:"; the
  `cl.exe`/`link.exe`/`UnrealBuildTool` check gets "(or the platform's compiler and build
  processes)".
- Document `--live scale-home` (with `--scale-home`, `--churn` and, for macOS/Linux, the explicit
  `--allow-unguarded-live`), `--load <profile>`, the `report_only` class and the new suites
  where the existing ones are documented (each suite's document owns its rows).

### CI type-check of the feature-gated code (`.github/workflows/ci.yml`)

Read 2026-12-03: `ci.yml`'s `rust-os` job runs on `windows-latest`, `macos-latest` and
`ubuntu-latest` (`fail-fast: false`; the Ubuntu leg has `continue-on-error`, so it is informational
and the macOS and Windows legs are required through the `rust` aggregate). Its all-features
clippy and test steps are Windows-only, so on macOS and Linux nothing compiles the
`perf`/`tracy` code or the new crates' feature sets: this is the gap described under "Verified
starting state". The change closes it with type-checks only (no run, no GPU needed):

1. In `rust-os`, after the `"GPUI: shipping bins"` step (after the cache save on purpose, like the other extra feature sets, so the saved cache stays the plain workspace build), add three steps, each with `if: runner.os != 'Windows'`:

```yaml
      - name: "Perf feature: type-check (macOS and Linux)"
        if: runner.os != 'Windows'
        run: cargo check -p keitora-harness --features perf --locked
      - name: "Tracy feature: type-check (macOS and Linux)"
        if: runner.os != 'Windows'
        run: cargo check -p keitora-harness --features tracy --locked
      - name: "Probe crates: every feature (macOS and Linux)"
        if: runner.os != 'Windows'
        run: cargo check -p keitora-loadgen -p keitora-probe-counters --all-features --locked
```

   The feature names are exactly the ones [04-counters-and-tracing.md](04-counters-and-tracing.md) defines (`keitora-harness`'s `perf` and `tracy`); if a name there changes, change it here. `tracy` is checked without `ZTRACING` (stub spans), the way 04's build matrix does first. `--locked` needs the `Cargo.lock` entries for the optional `gpui-pre-ztracing`/`tracy-client`/`tracing-tracy` packages to be committed with the change that adds the features.
2. **Gating rule.** Each step gates (a failure fails the leg) unless the hosted runner lacks something it needs. The one foreseeable lack is the C++ compiler or system libraries `tracy-client` builds against: the macOS image has clang and the Ubuntu image has `g++`, so both are expected to work and the steps start **gating**. The implementer verifies on the first PR run of the change; if the Tracy step fails only for a missing tool, that single step gets `continue-on-error: true` with a one-line comment saying why, and the other two stay gating. The Ubuntu leg is informational anyway (`continue-on-error` at the job), so a Linux-only failure never blocks, and macOS is the leg whose result matters.
3. **`scripts/ci-local.ps1` must change with it.** Its drift guard refuses to run when a `run:` line of a mirrored job is neither mirrored nor listed in `$notMirrored` (key `"<file>|<job>|<run line>"`, see the `$notMirrored` hashtable). The three new lines are non-Windows steps this Windows script cannot run, so list them: `$notMirrored['ci.yml|rust-os|cargo check -p keitora-harness --features perf --locked'] = 'macOS and Linux only'`, and the same for the other two exact lines. (This corrects the earlier note that `ci-local.ps1` needs no change; `release-check.yml` stays unchanged.)
4. Cost: `-p keitora-harness --features ...` resolves features per package selection, so the macOS leg rebuilds many dependencies (the same reason the workflow's comments give for `--workspace` in the test step); expect a few extra minutes per leg, accepted as the price of the gap closing. The workspace-wide clippy of `scripts/cross-check.ps1` (Windows host, both targets) remains the stricter local check; CI only checks.

### `.github/workflows/release-check.yml`

Checked: no change. It is Windows-only and never gating; it builds
`-p keitora-harness -p keitora-perf --features keitora-harness/perf` (not `keitora-loadgen` or
`tracy`) and runs the default mock suites with `--no-confirm --update-baselines --baselines <temp>`.
Scale-home and loaded suites are opt-in, so they do not run there; the new mock suites join the
smoke automatically, and a failure only warns. Its `paths:` filter already matches `tools/**` and
`crates/**`, so a new member triggers it. `scripts/ci-local.ps1` mirrors the workflow's commands
and needs no change. Revisit only if a new dependency stops `cargo build --locked` from
resolving (a missing `Cargo.lock` entry).

## Decisions that apply

- Cross-platform is a hard rule (above).
- macOS/Linux: code must build there; numbers are owed until someone runs them on those machines.
- `live-snapshot.ps1` stays Windows-only.
- Risk: macOS/Linux — mitigated by `scripts/cross-check.ps1`.

## Acceptance criteria

- `perf.ps1` and `test-home.ps1` run without `.exe` assumptions or `-j 4` and resolve binaries per OS (exact changes above).
- `scripts/cross-check.ps1` gains `-Features`, and all six invocations above pass with the new crates and features.
- `crates/keitora-probe-counters` and `tools/keitora-loadgen` are listed in workspace `members`.
- `perf.ps1` builds `keitora-loadgen` (and `keitora-test-home` with `--churn`), and on Windows brackets **every** `--live` run (scale-home, isolated-patched, and the isolated redraw loaded suite) with `live-snapshot.ps1`, setting `KEITORA_PERF_BRACKETED=1` only inside the bracket.
- `release-check.yml` stays unchanged (verified above). `ci.yml` gains the three type-check steps for macOS and Linux and `scripts/ci-local.ps1` lists them in `$notMirrored` so its drift guard passes.
- The README states that `live-snapshot.ps1` is Windows-only and that the in-app guard is the only check elsewhere.
- No Windows-only metric appears in any gate.

## Out of scope

- Rewriting the scripts in another language.
- macOS/Linux baseline numbers.
- CI perf gating (running suites in CI); the type-check steps above are in scope.
- An equivalent of `live-snapshot` on macOS/Linux.
