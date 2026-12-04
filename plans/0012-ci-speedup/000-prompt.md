# 0012 — Speed up Windows CI — implementation entry point

Proposal: `plans/0012-ci-speedup.md` (read it first, especially "Concrete decisions (singletonized)").
Branch: `llm/andrew/keitora/0012-ci-speedup` (off `main`).
Task: `#12`.

## Goal
Cut the `rust-os (windows-latest)` CI leg from ~49 min toward ≤15 min (≤20 acceptable) with no loss of
coverage. macOS/Linux must not regress.

## Stages (sequential; test each before the next)
- `010-nextest-and-dedupe.md` — levers A + B. Core change: install nextest (own pinned action), run the
  suite with it, stop the feature step re-running the whole suite, keep a doctest step, upload JUnit.
- `020-test-home-template.md` — lever C. Make `keitora-test-home` seed a git template once and copy it
  per test. **Ships with unit tests** (new logic, non-optional per project rules).
- `030-windows-runner-io.md` — lever D. Defender exclusions + Dev Drive on the Windows leg, fail-soft.
- `040-cache-hygiene.md` — lever F. Stop the yarn cache growing; trim superseded caches on main.

Lever E (sharding) is **out of this PR** — conditional on the PR's CI numbers, decided at the review gate.

## Test rigor
- `cargo build --workspace` and `cargo test --workspace` (or `cargo nextest run`) must stay green on this
  machine (macOS). Windows-only behaviour is validated by the PR's CI run, which is also where D's
  Defender/Dev-Drive measurements and the nextest timings come from.
- Stage 020 adds `#[cfg(test)]` coverage in `keitora-test-home` and must pass locally.
- CI YAML changes can't be fully run locally; validate with `actionlint` if available and careful review.
