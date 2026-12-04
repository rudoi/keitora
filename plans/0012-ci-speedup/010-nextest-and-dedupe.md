# Stage 010 — nextest + dedupe the feature test run (levers A + B)

## Goal
Replace the two `cargo test` steps in `ci.yml` with nextest, run the suite as one cross-binary pool,
and make the feature-gated step run only the gated packages' tests. Add a doctest step and JUnit upload.

## Implementation
1. **`.github/actions/setup-nextest/action.yml`** (new composite action):
   - `NEXTEST_VERSION` = latest stable cargo-nextest at implementation time (check releases).
   - `bash` step: map `$RUNNER_OS`+`$RUNNER_ARCH` → target triple; download
     `.../releases/download/cargo-nextest-${V}/cargo-nextest-${V}-${TARGET}.tar.gz`; `sha256sum -c`
     against an embedded per-target hash; untar into `$RUNNER_TEMP/nextest`; `echo` that to `$GITHUB_PATH`.
   - Hard-fail on checksum mismatch. Only `actions/*` + shell (keeps the repo rule).
2. **`.config/nextest.toml`** (new): `[profile.ci]` `fail-fast = false`,
   `failure-output = "immediate-final"`, `[profile.ci.junit] path = "junit.xml"`,
   `slow-timeout = { period = "30s", terminate-after = 4 }`, no retries. Leave a commented test-group
   override block for future flake handling.
3. **`.github/workflows/ci.yml`** (`rust-os` job):
   - After `setup-rust`, add `uses: ./.github/actions/setup-nextest`.
   - Replace `cargo test --workspace --locked --no-fail-fast` with
     `cargo nextest run --workspace --locked --profile ci`.
   - Add after it: `cargo test --doc --workspace --locked` (nextest skips doctests).
   - Replace the Windows "GPUI: feature-gated tests" step's `cargo test ...` with
     `cargo nextest run --workspace --lib --bins --features keitora-harness/perf,keitora-harness/screenshot --locked --profile ci --no-tests=warn -E 'package(keitora-app) + package(keitora-harness)'`.
   - Leave the clippy steps unchanged. Leave the Save/trim step where it is.
   - After each nextest step, upload JUnit: `actions/upload-artifact@v5`, `if: always()`,
     `path: target/nextest/ci/junit.xml`, `name: nextest-junit-${{ matrix.os }}-<suite>`.
4. Keep `release-check.yml` / `release.yml` as they are (out of scope), unless they share the composite
   and break — they don't use these steps.

## Validation
- `cargo nextest run --workspace` green locally (install nextest locally if absent; do not require it).
- `cargo test --doc --workspace` green.
- `actionlint .github/workflows/ci.yml` clean if available; else re-read the YAML carefully.
- Confirm the filterset `package(keitora-app) + package(keitora-harness)` selects >0 tests
  (`cargo nextest list --features ... -E '...'`).

## Commit
`ci(test): run tests with nextest and stop the feature run re-running the whole suite`
