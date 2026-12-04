# Speed up CI: cut the Windows job from ~50 min

## Goal

The `rust-os (windows-latest)` leg of `ci.yml` takes ~49 min on `main` and ~58 min on PRs. It gates the
required `rust` check, so every PR waits on it. Target: **Windows ≤ 15 min wall-clock on a warm cache**,
with no loss of coverage. macOS (~6 min) and Linux (~14 min) should not get slower and should get faster
where the same changes apply.

## Findings (what the time is actually spent on)

From run `47237182402` (push to `main`, cold cache) and `47227400950` (PR):

| Windows step | Time | Of which |
|---|---|---|
| `cargo clippy --workspace --all-targets` | 4 min | dependency + workspace check |
| `cargo test --workspace` | **23 min** | compile ≈ 4.5 min, **execution ≈ 18 min** |
| clippy shipping bins + every-feature | 2 min | |
| `cargo test --workspace --lib --bins --features keitora-harness/perf,keitora-harness/screenshot` | **19 min** | compile ≈ 2.5 min, **execution ≈ 16 min** |

1. **Execution, not compilation, dominates.** About 35 of 49 minutes are spent running tests. Caching
   and Rust build configuration can only touch the remaining ~10.
2. **One binary is the outlier.** `keitora_live` unit tests take **676 s on Windows vs 21 s on macOS
   and 16 s on Linux**. Windows runs 902 tests there and macOS runs 510. The ~390 Windows-only tests
   (`sessions::tests` 107, `server::lifecycle` 87, `flows::tests` 72, `tasks::tests` 61 (mostly
   `real_projects`), `real::tests` 32, …) finish one every 1–4 s. Most of these are gated per test with
   `#[cfg(windows)]`, not by whole module: only `server::lifecycle::tests`, `server::winproc`,
   `tasks::tests::real_projects` and `tasks::tests::launched` are whole-module `#[cfg(windows)]`;
   `sessions::tests`, `flows::tests`, `real::tests` and `sessions::launcher` are `#[cfg(test)]` modules
   whose Windows-only tests are gated item by item (some of their tests, e.g. the `src`-scanning ones,
   run everywhere). This matters for C: a filterset can't select "the Windows tests" by module name.
   Other Windows-heavy binaries: `keitora_app` 137 s (macOS 49 s), `live_canary` 86 s (macOS 6 s),
   `keitora_tasks` 53 s (macOS 4.5 s), `keitora_bundle` 40 s, `keitora_test_home` 37 s (macOS 3 s).
3. **Hypothesis (unmeasured):** most of that cost is real Test-home seeding. `TestHome::temp` / `create`
   (`tools/keitora-test-home/src/home.rs`, `seed.rs`) runs `git init`, `add`, `commit`, then one
   `worktree add` per worktree, plus `make_changes` commits, for every project in the world, on every
   test. Process spawns and small-file I/O are slow on Windows runners, and Defender scanning makes them
   slower. The other Windows-only modules (`server::lifecycle`, `server::winproc`, `sessions::launcher`)
   spawn real processes and job objects, and may be a second cost centre.
4. **The feature-gated test step re-runs nearly everything.** It exists only for the `perf`/`screenshot`
   gates in `keitora-app` (its lib) and `keitora-harness` (its bins). It also re-runs `keitora_live`
   (671 s again), `keitora_tasks`, `keitora_core` and the rest: about 16 min of duplicate execution.
5. **`cargo test` runs test binaries one after another.** Tests are only parallel within a single
   binary, so `keitora_live`'s 11 minutes never overlap `keitora_app`'s 2.
6. **The cache missed on both recent Windows runs.** The exact key changed with `Cargo.lock`, and the
   prefix fallback found nothing, because older Windows entries had been evicted: the repo sits at about
   10.7 GB against the 10 GB quota. The yarn entries are 1.2–1.4 GB each even though the scripts job
   needs only biome, tsc and vitest. `setup-node-yarn`'s `restore-keys` restores an old cache and re-saves
   it whole whenever `yarn.lock` changes, so it only ever grows.

## Scope

**In** (user-selected levers, all six):

- **A. Dedupe the feature-gated test run**: run only the feature-gated packages' tests in that step.
- **B. Adopt cargo-nextest** on all three OSes: a cross-binary global test pool, per-test timings
  (JUnit), and per-test retries off by default. Install it as a **pinned, SHA-256-verified binary
  download** in a local composite action, which keeps the "actions/* only" rule. This is the user's
  choice over `taiki-e/install-action`, the installer Zed, tokio and uv use.
- **C. Make the slow Windows tests cheaper**: seed a template Test home once and copy it per test
  instead of re-running git. **This is gated on B's measurement**: if the timings point elsewhere, C is
  redesigned in Refine before implementation.
- **D. Windows runner I/O**: Defender exclusions for the workspace, cargo home and temp dir, and a
  Dev Drive (ReFS) for `target/` and `TEMP`. All of it as inline PowerShell, so the actions-only rule
  still holds.
- **E. Shard Windows test execution** across parallel jobs from one nextest archive, **only if A–D
  leave Windows above target**.
- **F. Cache hygiene**: stop the yarn cache growing, budget the entries under quota, and make the
  Windows cargo entry survive.

**Out:** changing *what* is tested (no test deletions or `#[ignore]` to save time); larger paid runners;
third-party actions (`Swatinem/rust-cache`, `taiki-e/install-action`, `samypr100/setup-dev-drive`);
`release.yml` / `release-check.yml` restructuring beyond what F needs for the shared cache quota;
sccache or a remote build cache.

## Architecture

The final shape of the `rust-os` Windows leg (macOS and Linux get the same test steps, minus the
Windows-only ones):

```
setup (checkout → [D] Dev Drive + Defender exclusions → toolchain → [B] nextest → cache restore)
clippy --workspace --all-targets                         (unchanged)
nextest run --workspace                                  [B] replaces cargo test; one pool
cargo test --doc --workspace                             [B] nextest does not run doctests
save cargo cache (main only)                             (unchanged position)
clippy --bins; clippy every-feature (Windows)            (unchanged)
nextest run --workspace --lib --bins --features …        [A] built as today, but only
    -E 'package(keitora-app) | package(keitora-harness)'     the gated packages' tests run
```

If E is needed, the Windows leg splits into a `build` job that runs the clippy steps and
`cargo nextest archive` for both feature sets, and N `test` jobs that each restore the archive and run
one `--partition`. The required `rust` check keeps its name and `needs` the new jobs.

## Technical design

### A. Dedupe the feature-gated run
- Keep the build invocation exactly as `ci.yml` has it today (`--workspace --lib --bins --features
  keitora-harness/perf,keitora-harness/screenshot`). The comment at `ci.yml:98-102` explains why: `-p
  keitora-app` resolves shared dependencies differently and rebuilds dozens of crates.
- Restrict **execution**, not the build: with nextest, use the filterset `-E 'package(keitora-app) |
  package(keitora-harness)'`. A filterset only selects which tests run, so feature unification and the
  build stay identical.
- If A ships before B, the plain-`cargo test` equivalent is a name filter: there is no `-p` that keeps the
  `--workspace` resolution. The decision: **land A together with B** and skip the interim form.
- Expected saving: ~15 min on Windows.

### B. cargo-nextest

**Prior art** (read from their workflow files): Zed (`run_tests.yml`, `.config/nextest.toml`), tokio
(`ci.yml`) and uv all run nextest in CI.
- All three install it with `taiki-e/install-action` (`tool: nextest`). Zed pins the action to a full
  commit SHA.
- The run line is `cargo nextest run --workspace --no-fail-fast` (Zed adds `--no-tests=warn`).
- Doctests run separately with `cargo test --doc`; tokio's CI notes that nextest doesn't support them.
- Zed's config uses a `test-groups` entry with `max-threads = 1` for tests that share a DB, `priority`
  overrides so the slowest tests start first, and `slow-timeout` with `terminate-after`.
- Zed handles Windows with a self-hosted 32-vCPU runner and sccache. That's out of scope here.

**Decision: pin and install it ourselves.** taiki-e/install-action does the same job (download a
release, verify its checksum), but this keeps the repo's "actions/* only" rule.

- New composite action `.github/actions/setup-nextest/action.yml`: download a pinned nextest release
  for the runner's OS/arch from the nextest GitHub release, verify it against SHA-256 constants kept in
  the action, and put it on `PATH`. Version and hashes live in one place; bumping means editing both.
- Run line, following the prior art: `cargo nextest run --workspace --locked --profile ci`
  (`--no-tests=warn` where a filterset may select nothing).
- `.config/nextest.toml`, modelled on Zed's:
  - a `ci` profile: `fail-fast = false` (matches `--no-fail-fast`), JUnit output to
    `target/nextest/ci/junit.xml`, `slow-timeout` to flag tests over 30 s with a generous
    `terminate-after` so a hung test fails rather than eating the job, and **no retries** so
    flakiness stays visible;
  - `priority` overrides to start the slowest tests first (the measured `keitora_live` Windows modules
    and `keitora_app`), so the long tail doesn't land at the end of the run;
  - `test-groups` with `max-threads = 1` for any test that must not run alongside another (see Risks).
- Upload the JUnit file as a workflow artifact on every OS, so per-test timings are available without
  re-running anything. That upload is the measurement C depends on.
- **Process-per-test semantics change.** Under nextest each test runs in its own process, so a lock
  that only serializes **in-process** shared state becomes unnecessary (harmless), while one guarding a
  **shared on-disk or system resource at a fixed path/name/port** stops serializing and could flake.
  The audit (done during Refine) found that **every lock tests use is in-process only** — none guards a
  fixed shared on-disk/system resource, because the tests pass per-test temp paths:
  - `keitora-tasks/src/test_env.rs` `ENV_LOCK` — guards `set_var`/`remove_var`; process-env only, so it
    becomes unnecessary (nextest gives each test a clean environment).
  - `keitora-terminal/tests/scrollback_memory.rs` `SERIAL` — guards an in-process global allocation
    counter; in-process only, fine.
  - `keitora-live/src/flows/drive_live.rs` `EDIT` — serializes a read-modify-write of a `Claims` file
    whose **path is supplied by the caller** (a per-home temp path in tests), not a fixed path; fine.
  - also in-process only, no action needed: `keitora-tasks/src/config.rs` `REGISTRY_WRITE` (serializes
    registry load-save; tests pass explicit paths), `keitora-app/src/counters.rs` `POSTED`,
    `keitora-live/tests/live_canary.rs` `DIR` (a per-process canary temp dir).
- **Residual (pre-existing) risk, not caused by nextest:** a handful of tests use fixed-name temp paths
  with no lock (e.g. `keitora-terminal/src/temp.rs` `app_temp_root()` → `<tmp>/keitora`, and several
  `temp_dir()/keitora-*-test` names in `keitora-core`/`keitora-live` diff tests). They don't collide
  under nextest (one process per test), and they already behaved this way under `cargo test`. Left as
  **out of scope** unless the Windows runs flake; flagged here so the behaviour is understood.
- **Net:** no test groups are needed for correctness. A `max-threads = 1` group is still available in
  `nextest.toml` if a flake surfaces, but the default is to ship without one.
- `#[ignore]`d tests stay unrun (nextest's default matches cargo's).
- Doctests: keep a `cargo test --doc --workspace --locked` step (nextest can't run them). The audit
  found exactly **one** runnable doctest in the workspace — `keitora-stream/src/lib.rs` (the `Screen`
  trait). The `keitora-tasks` `config.rs` and `github/backend/api.rs` fenced blocks are ` ```toml ` /
  ` ```json ` and are **not** compiled by rustdoc, so the earlier claim that they are doctests was
  wrong. The `--doc` step is therefore nearly a no-op (seconds), but it's kept so a future `///`
  example is actually compiled rather than silently skipped.
- Local use stays optional: `cargo test` must keep passing, so nothing may *require* nextest. A `yarn`
  or `cargo` alias for nextest is a nice-to-have.

### C. Cheaper Test homes (gated on B's timings)
Design for the git-seeding hypothesis:
- Split `TestHome::create` into an expensive, **path-independent** part (the git repos under `repos/`,
  seeded by `seed.rs`) and a cheap, **path-dependent** in-process part (registry with absolute paths,
  marker, home dirs, task DBs).
- Build the expensive part once per world into a **cross-process template directory**: under nextest,
  every test is its own process, so a per-process `OnceLock` would never be reused. Key the template by
  a hash of the `World`, the seed module's source (`include_str!("seed.rs")`, so seed changes invalidate
  it automatically) and the git version. Build it under a temp name and `rename` it into place
  atomically; a racing loser discards its copy.
- Per test: recursively copy `repos/` from the template, then **repair the git worktree links** with
  in-process text rewrites, spawning no git: each worktree's `.git` file and each
  `.git/worktrees/<name>/gitdir` hold absolute paths. Then run the cheap part.
- `TestHome::create` and `TestHome::temp` keep their signatures and behaviour. The CLI (`keitora-test-home`
  binary, `scripts/test-home.ps1`) keeps building a real home from scratch, with no template.
- Tests (in `keitora-test-home`): a copied home is equal to a freshly seeded one (git status/log per
  worktree, worktree list resolves, registry paths inside the new root); concurrent template builders
  converge on one template; changing the world changes the key.
- If B shows the cost is elsewhere (for example `server::lifecycle` real process spawns), C becomes "fix
  the top N measured hot spots" and returns to Refine with the data.

### D. Windows runner I/O
- One step at the start of the Windows leg (inline `pwsh`):
  - `Add-MpPreference -ExclusionPath` for `$GITHUB_WORKSPACE`, `~/.cargo`, `~/.rustup` and the temp dir,
    and `-ExclusionProcess` for `cargo.exe`, `rustc.exe`, `link.exe`, `git.exe` and the test binaries'
    directory. Measure first: if Defender real-time protection is already off on the current image
    (`windows-2025-vs2026`), this step is a no-op and gets dropped.
  - A Dev Drive: create a VHDX, format it `-DevDrive` (ReFS), mount it, and point `CARGO_TARGET_DIR`,
    `TEMP`/`TMP` (where `tempfile` puts Test homes) and optionally `CARGO_HOME` at it. Cache paths in
    `setup-rust`/`save-rust-cache` must follow `CARGO_TARGET_DIR`.
- A/B: compare one run with and one without D on otherwise identical commits, using B's JUnit timings
  plus step times. Keep each half of D only if it pays for itself.

### E. Sharding (conditional)
- Only if Windows is still above 15 min after A–D.
- A `rust-windows-build` job runs clippy and `cargo nextest archive` for the default and the feature
  sets, then uploads them. N `rust-windows-test` jobs each run `nextest run --archive-file … --partition
  hash:k/N` (`hash:` keeps a test on the same shard across runs).
- The checkout path must match across jobs (it does on hosted runners: `D:\a\keitora\keitora`), because
  `env!("CARGO_MANIFEST_DIR")` paths are baked into the test binaries. The audit confirmed this is
  load-bearing: tests read repo files at runtime via the manifest dir (e.g. `keitora-bundle` tests read
  `../../.github/workflows/release.yml`; `keitora-live`/`keitora-core` tests scan `src`). So each shard
  needs the **source tree checked out at the same path**, not just the archive.
- Binaries invoked by tests must be in the archive: `CARGO_BIN_EXE_keitora-fake-agents` (the
  `keitora-fake-agents` integration tests) **and** `CARGO_BIN_EXE_keitora-test-home`
  (`tools/keitora-test-home/tests/command.rs`). Verify both are archived; include them explicitly if
  `nextest archive` doesn't pick them up.
- The required `rust` aggregate adds the new jobs to `needs` and keeps its name.

### F. Cache hygiene
- yarn: drop `restore-keys` (or key on the lockfile only) so a lockfile change starts clean instead of
  re-saving everything that ever was. If the node deps are as small as they look, cache `node_modules`
  (or nothing) instead of the yarn v1 global cache.
- Budget: list every entry family (cargo ×3 OS, cargo-release, cargo-release-check, yarn ×2, fork
  build) with its size, and get the total under ~8 GB. Options: trim `target/` further before saving,
  for example `target/debug/deps/*.pdb` and test executables (debug info is already off); delete
  superseded same-prefix entries after a `main` save (`gh cache delete`, needs `actions: write` on that
  job only).
- Keep "PRs only restore, `main` saves".

## Dependencies
- nextest release artifacts (pinned version + SHA-256) downloadable from the runners.
- B before C (C needs B's timings) and before E (E uses nextest archives). A ships with B.
- D and F are independent of each other and can land in any order.

## Risks
- **Hidden shared-resource coupling under process-per-test** (B). A lock guarding a fixed path, pipe or
  port silently stops serializing. **Audited during Refine: no such coupling found** — every lock tests
  use is in-process only, and tests pass per-test temp paths (see design B). Residual mitigation: still
  run the nextest suite several times on Windows before switching the required leg, and keep a
  `max-threads = 1` group ready in `nextest.toml` if a flake surfaces.
- **Process-spawn overhead** (B): about 2,700 test processes per Windows run. Expect 1–2 min of overhead,
  far outweighed by the cross-binary pool. Confirm with the measured numbers.
- **Template drift** (C): a stale template could hide a seed change. The key includes the seed source
  hash and the git version; tests compare copies with fresh seeds.
- **Dev Drive availability** (D): needs Windows 11 / Server 2025 (`windows-2025` images qualify). If
  `windows-latest` moves or the feature is missing, the step must fail soft back to the plain disk.
- **Baked-in paths** (E): archives depend on identical checkout paths across jobs.
- **Cache quota** (F): sharding adds no cache entries (shards use the archive, not the cache), but
  measure the new archive artifact size.

## Open questions
1. Is Defender real-time protection active on `windows-2025-vs2026` hosted images? (Measure in D — the
   only question that can't be answered without a CI run.)
2. ~~Does any test rely on running in the same process as another?~~ **Resolved (Refine audit):** no.
   All test locks are in-process only; no fixed-path shared-resource coupling.
3. ~~nextest as the default local alias, or opt-in?~~ **Resolved: opt-in.** `cargo test` must keep
   passing (nothing may require nextest); a `yarn`/`cargo` convenience alias is a nice-to-have, not a
   default.
4. ~~15 min target, or is ~20 min good enough to skip E?~~ **Resolved (user): target 15 min; 20 min is
   acceptable.** So E (sharding) is attempted only if A–D leave Windows above ~20 min, not merely above 15.
5. ~~Keep the actions-only rule, or adopt rust-cache?~~ **Resolved (user): adopt both
   `Swatinem/rust-cache` and `taiki-e/install-action`, each pinned to a commit SHA.** The rule is now
   "third-party actions allowed when SHA-pinned (version in a trailing comment)." rust-cache replaces
   the hand-rolled `setup-rust`/`save-rust-cache` cargo caching in `ci.yml` (it keys on more inputs and
   prunes to bound the quota — lever F); taiki-e installs nextest (replacing the hand-rolled
   `setup-nextest`, which failed on Windows: get.nexte.st served different bytes per client OS, breaking
   the embedded-hash check). `dtolnay/rust-toolchain` still offers nothing (the toolchain file pins
   everything), so it's not adopted. The release workflows keep `setup-rust`/`save-rust-cache` for now.

## Concrete decisions (singletonized)

Resolved so implementation is mechanical:

- **nextest version**: pin the latest stable `cargo-nextest` release at implementation time (a single
  `NEXTEST_VERSION` constant in the action). Embed the per-platform SHA-256 for the three runner targets
  (`x86_64-pc-windows-msvc`, `x86_64-apple-darwin` / `aarch64-apple-darwin`, `x86_64-unknown-linux-gnu`)
  taken from the release's published `.sha256` sidecar files. Bump = edit version + hashes together.
- **Install action shape** (`.github/actions/setup-nextest/action.yml`, composite): a `bash` step that
  picks the target from `$RUNNER_OS`/`$RUNNER_ARCH`, downloads
  `https://github.com/nextest-rs/cargo-nextest/releases/download/cargo-nextest-${V}/cargo-nextest-${V}-${TARGET}.tar.gz`
  (fall back to the `get.nexte.st` mirror), verifies `sha256sum -c` against the embedded hash, untars
  `cargo-nextest` into a dir, and appends that dir to `$GITHUB_PATH`. Fails the job on hash mismatch.
- **Run lines** (replace the two `cargo test` steps):
  - main suite: `cargo nextest run --workspace --locked --profile ci`
  - feature suite (lever A): `cargo nextest run --workspace --lib --bins --features
    keitora-harness/perf,keitora-harness/screenshot --locked --profile ci --no-tests=warn -E
    'package(keitora-app) + package(keitora-harness)'` (nextest filterset union is `+`)
  - doctests: `cargo test --doc --workspace --locked` (unchanged, both suites covered by the one doc run)
- **`.config/nextest.toml`**: `[profile.ci]` with `fail-fast = false`, `failure-output = "immediate-final"`,
  `[profile.ci.junit] path = "junit.xml"`, and `slow-timeout = { period = "30s", terminate-after = 4 }`
  (flag at 30 s, kill a genuinely hung test at 2 min). A commented-out `[test-groups]` +
  `[[profile.ci.overrides]] test-group` example left in place for future flake handling. No retries.
- **JUnit upload**: `actions/upload-artifact@v5` with `if: always()`, path `target/nextest/ci/junit.xml`,
  name `nextest-junit-${{ matrix.os }}`. This is the measurement lever C and the review gate read.
- **Lever C template location**: `std::env::temp_dir().join("keitora-th-template").join(<key>)`, where
  `<key>` = short hex of `blake3`/`DefaultHasher` over (`serde_json` of the `World`,
  `include_str!("seed.rs")`, `git --version` output). New private module
  `tools/keitora-test-home/src/template.rs`; `TestHome::create` calls it; signatures unchanged.
- **Lever D fail-soft**: the Dev Drive + Defender step is `continue-on-error: false` but each command
  guarded so a missing cmdlet logs and skips rather than fails; if the Dev Drive isn't created,
  `CARGO_TARGET_DIR`/`TEMP` stay at defaults. Gate the whole step behind `runner.os == 'Windows'`.
- **Lever E**: **not implemented in this PR.** It's conditional on A–D leaving Windows above ~20 min,
  which is only known after the PR's CI runs. Captured as a follow-up task, decided at the review gate.
- **Lever F budget**: drop `setup-node-yarn`'s `restore-keys`; key yarn only on `yarn.lock`. Add a
  `main`-only "trim superseded caches" step (needs `actions: write`, scoped to that job) that deletes
  stale same-prefix entries via `gh cache delete`. Keep "PRs restore, main saves".

## Complexity assessment
**Medium.** Files: `ci.yml`, two or three composite actions (a new `setup-nextest`, plus `setup-rust`,
`save-rust-cache` and `setup-node-yarn` edits), a new `.config/nextest.toml`, `tools/keitora-test-home`
(`home.rs`, `seed.rs`, a new template module), and possibly test-group or lock changes in
`keitora-live`/`keitora-tasks`. That's about 8–12 files across CI and one test-support crate, with real
design decisions in C and E.

Recommendation: **skip Fracture** (one document is enough), **keep Singletonize**, and run a **light
Loss check**.

## Outcome (final)

The per-lever work landed (nextest + feature-run dedupe, SHA-pinned rust-cache + nextest install,
the Test-home git template, Defender/TEMP exclusion, the robust gauge test), taking the Windows job
from ~49 to ~40 min. But the measurement showed a hard floor on one 4-core `windows-latest` runner:
~18 min of test execution (71.8 test-CPU-min / 4 cores) + ~15 min compile, so the 15–20 min target
is unreachable there with code changes alone. Hash-sharding to add cores hit a nextest-archive
portability wall (`keitora-app` reads its Lucide icons from the cargo registry at runtime, absent on
archive-run shard runners).

The decisive change, given a solo maintainer who can't justify larger runners or ~40-min PR latency:
**the PR gate is now Linux-only** (`ci.yml`: `rust-linux` + `fmt` + `scripts`, all on the cheap 1x
runner), and the **Windows + macOS suites moved to an on-demand workflow** (`native-tests.yml`,
`workflow_dispatch`), run before a release or when touching platform-specific code. This trades
continuous Windows/macOS coverage for cost and turnaround; the accepted risk is that a platform
regression can land between ad-hoc runs. See task #14 for the finer platform-relevance split, and the
repo ruleset enforces no required status checks, so this is purely a workflow-trigger change.
