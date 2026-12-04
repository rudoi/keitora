# Stage: CI workflows

**Goal:** the GPUI crates are built, linted and tested in every feature configuration on 3 OSes; the
Linux leg has GPUI's packages; the Windows release build (fxc) and a perf smoke run off the PR path.

**Prerequisites:** proposal + revisions.

**Implementation:**
- `ci.yml` `rust-os`: append `libxkbcommon-dev libxkbcommon-x11-dev libxcb1-dev libfontconfig-dev
  libwayland-dev` to the Linux apt step (folded `run: >-`); after "Save cargo cache", five steps:
  `cargo clippy --workspace --bins`, `... --bins --features keitora-gpui/perf`,
  `... --bins --features keitora-gpui/screenshot`,
  `... --all-targets --features keitora-gpui/perf,keitora-gpui/screenshot` (all `--locked -- -D warnings`),
  `cargo test --workspace --features keitora-gpui/perf,keitora-gpui/screenshot --locked`.
- `.github/workflows/gpui-release-check.yml`: `push: main` + `workflow_dispatch`, own concurrency group,
  read-only token; Windows job: setup-rust (`key-prefix: cargo-gpui-release`), the release build
  `scripts/gpui-perf.ps1` makes, cache save on main with a release trim, animations on, perf smoke
  into `$env:RUNNER_TEMP` that warns (never fails), artifact upload.
- `gpui/app`: `#[cfg_attr(not(windows), allow(dead_code))]` on `live_perf::proc_stats::Memory` and
  `PatchedBoot::bin`.

**Validation:** actionlint (pinned) clean; each new cargo command run locally at `-j 4`; the release
build succeeds locally (fxc found).

**Commit:** `ci(gpui): build, lint and test the GPUI crates in every feature set on three OSes`
