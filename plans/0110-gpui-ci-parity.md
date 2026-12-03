# 0110 — GPUI: CI parity (ci.yml for the GPUI crates on 3 OSes)

Phase CI of `plans/gpui-poc-completion.md`. Local only: nothing is pushed, no Actions run is
triggered. The first real GitHub run is owed to the user (P10).

## Goal

`ci.yml` builds, lints (`-D warnings`) and tests every GPUI crate (`gpui/model`, `gpui/terminal`,
`gpui/backend`, `gpui/app`, `gpui/perf`) on Windows, macOS and Linux, in every feature configuration
that ships or is used, while the React/Tauri jobs stay green. The workflows are validated on this
machine with a pinned, checksum-verified `actionlint` and a `scripts/ci-local.ps1` dry run that mirrors
each Windows-runnable job step by step.

## What exists today

- `ci.yml`: `fmt` (ubuntu), `rust-os` (windows/macos/ubuntu; ubuntu is `continue-on-error`,
  "informational until promoted"), the `rust` aggregator (the required check), and `frontend`.
  `rust-os` runs `cargo clippy --workspace --all-targets --locked -- -D warnings` and
  `cargo test --workspace --locked`.
- The GPUI crates are **already root workspace members**, so `rust-os` already builds them, but only
  in one configuration: `--all-targets` unifies the dev-dependency `test-support` feature into the bin.
- The Linux leg installs only Tauri's apt packages. With GPUI in the workspace it now also needs
  GPUI's link-time libraries, so that leg fails today (masked by `continue-on-error`).
- `release.yml` builds only the Tauri bundle (`yarn tauri:bundle`, `-p`-scoped by Tauri), so it never
  builds the GPUI crates. Untouched here; the GPUI release pipeline is #112.

## Scope

**In:**
1. Linux apt packages for GPUI in the `rust-os` Linux step (fixes the existing workspace leg).
2. GPUI feature-configuration checks in `rust-os` on all 3 OSes.
3. A non-gating Windows `gpui-release` job: the release build (proves `fxc.exe` is found) plus an
   opportunistic perf-harness smoke run, on `push` to `main` and `workflow_dispatch` only.
4. `workflow_dispatch` trigger on `ci.yml`.
5. `scripts/ci-local.ps1`: pinned actionlint + every Windows-runnable step, `-j 4`, drift guard.
6. Docs: `gpui/perf/README.md` (CI section), a short CI note in `gpui/FRICTION.md`, what is owed.

**Out:** the GPUI release pipeline (#112), packaging (#106), the herdr fork's CI (#86), promoting the
Linux leg to required, a self-hosted GPU runner, changing `release.yml`.

## Technical design

### Build requirements (researched in the cargo registry, gpui-pre 0.3.14 / gpui-kit 0.11.0)

| OS | Need | Why |
|---|---|---|
| Linux | `libxkbcommon-dev`, `libxkbcommon-x11-dev` | `xkbcommon 0.8` links `xkbcommon` and `xkbcommon-x11` with `#[link]` (gpui-pre-linux enables its `x11` and `wayland` features). Link-time, so clippy (check) passes without them but `cargo test` fails to link. |
| Linux | `libfontconfig-dev` (pulls `libfreetype-dev`) | Needed by clippy too (build scripts run under check). `yeslogic-fontconfig-sys` probes `pkg-config fontconfig` unless `RUST_FONTCONFIG_DLOPEN`; `freetype-sys 0.20` uses system freetype ≥ 24.3.18 via pkg-config, else compiles a bundled copy with `cc`. Both come from `zed-font-kit` (gpui-pre-wgpu `font-kit`). |
| Linux | `libxcb1-dev` | x11rb's `allow-unsafe-code` links `-lxcb`. Already pulled in by GTK and xkbcommon-x11, listed explicitly. |
| Linux | `libwayland-dev` (belt and braces) | `wayland-sys` gets `dlopen` from gpui-pre-linux (`wayland-backend/dlopen`) and `wgpu-hal`, so today nothing links libwayland; installing it keeps the build working if that unification ever changes. Cheap. |
| Linux | not needed | `libvulkan-dev` (`ash` uses `libloading`), `libx11-xcb-dev` (`x11rb` is pure Rust), Xvfb (all 146 GPUI tests run on GPUI's `TestAppContext`, no display; no test opens a platform window). |
| macOS | nothing extra | gpui-kit turns on `runtime_shaders` for `gpui_platform`, so gpui-pre-apple's build script only runs `cbindgen` (a Rust build-dependency) and stitches the shader source; no `xcrun metal` and no Metal toolchain download (relevant on Xcode 26 images). |
| Windows | `fxc.exe` for **release** builds only | gpui-pre-windows' build script compiles HLSL with `fxc` under `not(debug_assertions)`, found via `GPUI_FXC_PATH`, `PATH` or the Windows SDK registry key. `windows-latest` ships the Windows 10/11 SDK. Debug builds (all of `rust-os`) never need it. |

### Feature configurations that matter (`gpui/app`)

`keitora-gpui` has `screenshot` (= gpui-kit `test-support` + `image`) and `perf` (Windows DWM/QPC
`windows-sys` features; render counters and perf runs). The code has many
`cfg(any(test, feature = "screenshot"[, feature = "perf"]))` items, and `test-support` changes element
types (`Observed<E>`), so every bin configuration is a distinct compile with its own dead-code risk
under `warnings = "deny"`. `--all-targets` unifies dev-dependency `test-support` into the bin, so the
**shipping bin (no `test-support`) is never compiled by CI today.** New `rust-os` steps, all OSes:

| Step | Covers |
|---|---|
| `cargo clippy -p keitora-gpui --bins --locked -- -D warnings` | the shipping bin, no test-support |
| `cargo clippy -p keitora-gpui --bins --features perf --locked -- -D warnings` | the perf build (`scripts/gpui-perf.ps1`'s config) |
| `cargo clippy -p keitora-gpui --bins --features screenshot --locked -- -D warnings` | the screenshot build |
| `cargo clippy -p keitora-gpui --all-targets --features perf,screenshot --locked -- -D warnings` | everything at once, tests included |
| `cargo test -p keitora-gpui --features perf,screenshot --locked` | feature-gated tests |

The other GPUI crates have no features; the workspace steps cover them. `perf`/`screenshot` must also
compile on macOS/Linux (every `cfg(windows)` item has a `cfg(not(windows))` twin per FRICTION), which
nobody has verified: this is the main thing the first real run may surface.

**Cache:** the steps run after the workspace test and **after** the cache save, so the saved cache keeps
today's composition (quota unchanged); the variants re-check their few differing crates per run
(check-only, rmeta). The steps are gating on Windows/macOS (the `rust` aggregator already requires
`rust-os`) and informational on Linux (the leg's existing rule).

### `gpui-release` job (Windows, non-gating)

- `runs-on: windows-latest`, `continue-on-error: true`, `if: github.event_name != 'pull_request'`,
  `timeout-minutes: 60`. Not in the `rust` aggregator.
- `setup-rust` with `key-prefix: cargo-gpui-release` (its own entry; never reads or evicts the debug or
  Tauri release entries), save on `main` only with the same trim rule.
- `cargo build --release --locked -p keitora-gpui -p keitora-gpui-perf --features keitora-gpui/perf`
  (exactly `scripts/gpui-perf.ps1`'s build): proves fxc is found on the hosted image.
- Perf smoke, `continue-on-error: true` on the step:
  `target/release/gpui-perf.exe --runs 1 --warmup 0 --no-confirm --update-baselines
  --baselines "$env:RUNNER_TEMP/gpui-baselines.json" --out "$env:RUNNER_TEMP/gpui-perf"` (`shell: pwsh`). The harness refuses
  to compare against `gpui/results/baselines.json` on a different machine (exit 2), so the smoke records
  into a throwaway file instead: a pass means every mock suite ran, wrote its report and every gated
  metric, and passed its checks. Numbers are never compared. The committed baselines are never touched.
- `actions/upload-artifact@v7` uploads `summary.json` + logs (`if: always()`), already scrubbed by the
  harness.

**Decision: perf numbers stay local-only.** Hosted runners have no GPU (DirectX falls back to WARP, a
software rasteriser; gpui-pre-windows enumerates DXGI adapters and WARP is one) and community reports
are mixed on whether native windows can be shown at all. The harness's gates assume this machine's
CPUs and refresh rate. So CI only answers "do the suites still run", opportunistically; if the first run
shows windows can't open, the step stays informational (or is removed) and the smoke remains
`ci-local.ps1 -PerfSmoke`.

### `scripts/ci-local.ps1`

- Runs each Windows-runnable step of `ci.yml` in order, stops at the first failure, prints a summary
  table (job / step / result / time), exit 0/1.
- Steps: `actionlint`; `fmt` (`cargo fmt --all --check`); `rust-os` (workspace clippy, workspace test,
  the five GPUI variant steps); `frontend` (`yarn install --frozen-lockfile`, `yarn biome ci src`,
  `yarn build`, `yarn test`); `gpui-release` (the release build; the perf smoke only with `-PerfSmoke`,
  because it opens windows on the user's desktop for minutes).
- Cargo commands get `-j <Jobs>` (default 4). `-Only <job,...>`, `-Skip <job,...>`, `-List`.
- **Drift guard:** before running, each cargo/yarn command the script mirrors (with its `-j` stripped)
  must appear verbatim in `ci.yml`; otherwise it fails with the missing line. One-way (CI steps the
  script lacks aren't detected), stated in the script header.
- CI's cache-only env (`CARGO_INCREMENTAL=0`, `CARGO_PROFILE_DEV_DEBUG=0`) is **not** mirrored: it changes
  no result, and setting it would rebuild the shared `target/` twice (once now, once for the next normal
  build). `HUSKY=0` and `CARGO_TERM_COLOR=always` are mirrored.
- **actionlint:** pinned `v1.7.12`, `windows_amd64.zip`, SHA-256 hard-coded in the script, downloaded
  into `target/ci-local/tools/actionlint-1.7.12/` (gitignored, not system-wide, reused when the hash
  still matches), verified before extraction, then run on `.github/workflows/*.yml`.
  shellcheck/pyflakes integrations are used only if present.
- Never touches herdr; the perf smoke uses mock suites and a throwaway `--baselines` file.

### Not verifiable locally (owed to the first real run)

macOS and Linux legs (apt list, the non-Windows `cfg` twins under each feature set, runtime-shader
build), the `gpui-release` job's fxc discovery on the hosted image, whether hosted Windows can show
GPUI windows (perf smoke), cache sizes against the quota, the `workflow_dispatch` trigger.

## Dependencies

None on other tasks. Uses only `actions/*` (the repo rule).

## Risks

- **Runner minutes:** five extra GPUI checks per OS; macOS minutes cost 10×. Mitigation: check-only
  except one test run; deps already cached; the release job runs only on `main`/dispatch.
- **Cache quota:** one more entry (`cargo-gpui-release`, Windows only). Variants never saved.
- **Non-Windows `cfg` twins** may fail under `perf`/`screenshot` on first run: that's the point of the
  check; fixes go in a follow-up.
- **Drift** between `ci.yml` and `ci-local.ps1`: the drift guard catches renamed/edited commands.

## Open questions (settled)

- Keep the Linux leg informational? **Yes** — Keitora doesn't ship on Linux; P10 asks only a smoke.
- Separate `gpui` job vs steps in `rust-os`? **Steps in `rust-os`**: reuses the restored target and the
  setup, no new matrix of runners.
- Perf smoke on PRs? **No** — release build cost; `main` + dispatch only.
- Cross-`cargo check --target` from Windows for macOS/Linux? **No** — sys-crate build scripts and
  pkg-config can't cross-probe meaningfully; it would need extra rustup targets on the user's toolchain.

## Revisions (automated review, binding)

Fact check + adversarial review (one read-only subagent). Folded in:

1. **ci-local step runner bug:** a step's stdout was captured with its exit code, so any step that
   printed output read as failed. Command output now goes to `Out-Host`; only the code is returned.
2. **Non-Windows dead code:** `live_perf::proc_stats::Memory` is constructed only under
   `cfg(windows)`, and `PatchedBoot::bin` is read only there; under `warnings = "deny"` any macOS/Linux
   test or `perf` build (and the shipping bin for `bin`) would fail. Both get
   `#[cfg_attr(not(windows), allow(dead_code))]`. Other `cfg(windows)` sites in `gpui/app` were
   audited by eye (twins present); `keitora-terminal` is a library, so its `pub` items can't trip
   dead-code. The rest is owed to the first real macOS/Linux run.
3. **Perf smoke can exit 2 for non-suite reasons:** a refresh interval GPUI can't report
   (`machine_for_update`), and suites that check animations are on while server images often turn
   "Show animations" off. The job turns client-area animations on (`SPI_SETCLIENTAREAANIMATION`) on the
   runner before the smoke; the refresh-rate case is documented. "A pass means every suite ran" is true;
   a failure doesn't necessarily mean a suite broke.
4. **`$RUNNER_TEMP` under pwsh** is `$env:RUNNER_TEMP` (plan text fixed; the YAML already was).
5. **Linux facts corrected:** clippy also needs fontconfig; wayland isn't linked because gpui-pre-linux
   itself turns on `wayland-backend/dlopen`; `libxcb1-dev` listed explicitly.

Advisory items taken:

- **Separate workflow** `gpui-release-check.yml` (own concurrency group, `push: main` +
  `workflow_dispatch`) instead of a job in `ci.yml`: a 60-minute job in `ci-${{ github.ref }}` would hold
  up the next `main` run. `ci.yml` gets no `workflow_dispatch` (dropped from scope).
- **Variant steps use `--workspace`** (`--features keitora-gpui/<f>`): `-p keitora-gpui` resolves features
  without Tauri, so shared deps would rebuild uncached every run, and the `-p` test step would be a full
  build. The workspace-scoped test step reruns the other crates' tests (fast) instead. Shipping-bin
  check is `cargo clippy --workspace --bins`, which also covers Tauri's and the CLI's non-test bins.
- **Smoke failures surface:** the step emits a `::warning::` and a job-summary line, then exits 0
  (instead of a silent step-level `continue-on-error`).
- **Release-cache trim** also drops `gpui_perf*` (the bin's underscore spellings).
- **Drift guard matches whole `run:` lines** (one-line `run: cmd` or a line of a `run: |` block) across
  every workflow and local composite action, not substrings anywhere.

Advisory items noted, not acted on:

- "The Linux leg fails today" is inferred, not observed: this branch has never had a CI run.
- `release.yml`'s PR path filter and cache key include `Cargo.lock`, so GPUI dependency bumps now trigger
  Tauri release builds on PRs and churn that cache. Out of scope (release pipeline work, #112).
- Cache growth: the GPUI graph enlarges all three debug caches plus the new release entry; watch the
  repo's 10 GB quota on the first runs.
