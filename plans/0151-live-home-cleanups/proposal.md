# 0151 — GPUI live home cleanups

Branch `llm/andrew/keitora/0151-live-home-cleanups`, off gpui-poc `a7d1fdac`. The research is in
`research/code-map.md`.

## Goal

Pay down the structure left by the live home's shell lane (#132) without changing behaviour. Make
the "where are we running" and "is this live" facts each live in one type, so that illegal
combinations can't be built and future work (#152, #104's sandbox profile) has one place to change.

## Scope

In:
1. **RegistryView**: one read-side view of the registry, shared by the backend's `State::load`
   and the settings `Registry`. It applies the lane scope and then the preview-local pick, in one
   place. Each writer keeps its own refusal message.
2. **One launch place enum**: `Launch { home, place: Place }` with
   `Place::{Live, Session(SessionPlace::{Sandbox, LiveShell})}`. It replaces the three `Option`
   fields, the precedence arm in `focus::sandbox::plan`, and the app's `SmokePlace`.
3. **Shared test fakes**: one `LiveReads` fake (plus `LANE` and `pane()`) for the terminal crate's
   two test modules. Backend-real's `sessions/tests.rs` builds its live home through the real
   `launch::live_smoke_launch`, not a copy of its lane resolution.
5. **`SandboxServer::live`**: the live gate moves into `HomeScope::LiveShell`, so no live home or
   server can exist without its gate. `with_live_gate` and the optional field go away.

Out (with reasons):
- 4. **Folding `live_gate::live_server` into `isolated::guards::capture_live`.** Dropped. They differ
  in strictness: `capture_live` has no pipe probe, no protocol requirement and no PID-reuse check,
  and it errors on missing markers. Folding would make isolated runs stricter, which is a
  behaviour change, and it would couple a pre-existing module to the new gate. It should be its
  own task if wanted.
- `cli.rs` flag rules. These check flags at parse time; they aren't a place representation.
- Noted, not fixed (behaviour):
  - The backend and settings share one `LiveActive`. If settings is the first to load after
    the picked project is removed, it forgets the pick and the backend never emits the reseed.
  - `diff::spec` reads the registry without the lane scope. That's harmless (it only reads the
    diff base), but it's inconsistent.

## Design

### 1. RegistryView (`gpui/backend-real/src/registry_view.rs`, `pub(crate)`)
`RegistryView { path, scope: Sandbox { root } | Live { pick: LiveActive, lane: Option<LaneScope> } }`.
- `load()` returns `Loaded { user, dropped, pick_forgotten }`. The order is unchanged: load,
  then the lane scope, then either the sandbox filter (with its dropped list) or the pick.
- `writable() -> Option<&Path>` (sandbox only), `sandbox_root()`, `is_live()`, `is_lane()`.
- `LaneScope` and `LiveActive` move into this module unchanged.
- `Home::view(pick)` builds it once in `RealBackend::with_parts`.
- `State` keeps the view, and `Settings::new` takes one view instead of four parameters.
- `State::load` keeps its dropped-entry log and the reseed; settings uses `.user`.
- `Home::writable_registry` and `Registry::writable` both go through `view.writable()` and keep
  their messages (`LIVE_REGISTRY_READ_ONLY`, `WRITES_SANDBOX_ONLY`).
- The clippy ban list (`gpui/backend-real/clippy.toml`) is unchanged.

### 2. Place enum (`gpui/backend-real/src/launch.rs`)
`Place` lives in backend-real, because `Sandbox` and `LiveShellLaunch` are backend-real types.
- `Launch::state_file()` is derived (sandbox only).
- `SessionPlace` helpers give the herdr home and root the app needs.
- `focus::sandbox::plan(backend, terminals, Option<&SessionPlace>)` →
  `Plan::{None, Serve(&SessionPlace), Refuse}`.
- `SessionSmokeRun.place: SessionPlace`, and `SmokePlace` is deleted. Picking the PLAN or LIVE_PLAN
  step list stays in the app.
- The refusal of managed terminals with the real backend outside a sandbox or the scripted live
  lane is unchanged.

Illegal states removed:
- a sandbox and a live shell lane at once;
- a state file without a sandbox;
- a session smoke on the plain live home.

### 3. Fakes (tests only)
- terminal: `#[cfg(test)] pub(crate) mod live_fake`, holding `FakeLive::healthy()` (public
  fields, an `AtomicUsize` call counter, `Send + Sync`), `LANE` and `pane()`. Both
  `live_gate_tests.rs` and `sandbox_server/tests.rs` use it.
- backend-real: expose `launch::live_smoke_launch` to tests (`pub(crate)`, as now). Make
  `sessions/tests.rs::live_smoke` call it with `LiveSignoff::for_tests()`.
- No new cross-crate `test-support` feature. If one is ever needed, `signoff_sites.rs` must first
  scan every crate's features, not only `keitora-ui-model`'s.

### 5. Gate in the scope (`gpui/terminal/src/sandbox_server.rs`)
- `HomeScope::LiveShell { allowed, gate: LiveGate }`, where
  `LiveGate(Arc<dyn LiveReads + Send + Sync>)` has a hand-written `Debug` and `PartialEq` by
  `Arc::ptr_eq`.
- `SandboxHome::live_shell(signoff, gate, spec)` and
  `SandboxServer::live(signoff, gate, spec, ops) -> Result<Self, SandboxError>`.
- `live_check` reads the gate from the scope.
- Unchanged:
  - the gate's order: AutoRun, then exclusivity;
  - the order inside `create`: cwd, then pane env, then gate;
  - the agent refusal.
- #104 adds `real_account` and its profile block to `SandboxHome::new` after `assemble`. The live
  path uses `assemble` directly, so it never runs that block.

## Order (each commit builds and passes tests on its own)
1. `test(gpui-terminal)`: the shared live fake.
2. `refactor(gpui-terminal)`: the gate lives in the live scope; `SandboxServer::live`.
3. `refactor(gpui)`: one launch place.
4. `refactor(gpui-backend-real)`: one registry view.
5. `test(gpui-backend-real)`: the live home test goes through the real live-smoke launch.

## Validation
- fmt; clippy in three configurations: all-targets, +perf, and +perf,screenshot.
- Workspace tests with `KEITORA_CONFIG_HOME` and `KEITORA_HOME` pointed at a temp dir, and every
  `HERDR_*`, `KEITORA_*` and `GIT_*` variable stripped first.
- yarn test; every commit builds.
- The sandbox E2E (`plans/0103-gpui-real-terminals/e2e.ps1`).
- No live smoke, and no `-DryRunSandbox` run: that run's gate reads the live herdr, and this task
  touches the live herdr in no way. The live path is covered by its unit tests, all through fakes.

## Risks
- Item 1 has the most behaviour surface. The existing live-registry tests plus a new table test
  of `RegistryView::load` cover it.
- Item 5: `SandboxHome` equality now compares gate pointers. That's only used in tests.
- Test churn in `launch.rs` tests (they assert on the old fields).

## Open questions
None. Item 4 is dropped, with the reason recorded in the final report.

## Refine cycle 1 (binding revisions)

An adversarial review checked this plan against the code. It found no blockers and confirmed the
file:line references. These revisions override the sections above.

**Registry view (item 1)**
- R1. `State::with_sessions` builds the view, because `State::new` in tests skips `with_parts`.
  `with_parts` hands `state.view.clone()` to `Settings::new`.
- R2. The writable check moves to `State::writable_registry()`, which keeps the name so the
  clippy.toml reasons and the call-site comments stay true. `Home::writable_registry` and
  `Home::is_live` are deleted, so the view becomes the one source of "is this live".
- R3. `State::sandbox_root` (used by `tasks.rs`) and settings' `registry.sandbox` use
  (`settings.rs:644`) read `view.sandbox_root()`.
- R4. `RegistryView::is_live()` keeps the `sandbox.is_none()` meaning. Settings' `live`
  (`matches!(tools, Tools::Live)`) is a different notion and stays as it is.
- R5. The order is unchanged. Lane scope, then the pick or the sandbox filter, is equivalent to
  today's code because `lane_scope()` is `None` on a sandbox home.
- R6. Settings still drops `pick_forgotten`. That is the known shared-pick limitation; a test pins
  today's behaviour so any later fix is deliberate.
- R7. `diff::spec` stays the one registry read outside the view, and that is recorded in the
  module docs.

**Gate in the scope (item 5)**
- R8. `HomeScope` and `SandboxHome` drop `PartialEq`/`Eq` if nothing compares them (the compiler
  will say), instead of comparing gates by pointer. `LiveGate`'s `Debug` prints `LiveGate(..)`.
- R9. A `LiveShellSpec { bin, data_dir, allowed, live, vars }` struct keeps
  `SandboxHome::live_shell(signoff, gate, spec)` and
  `SandboxServer::live(signoff, gate, spec, ops)` under clippy's argument limit.
- R10. In `real_live_host`, the gate (`RealLiveReads::new`) is now built before the home is
  checked. The two orders differ only when both would fail; that is accepted and recorded. The
  order inside `create` (cwd, then pane env, then gate) is unchanged.
- R11. The commit scope is `refactor(gpui)`, since it touches terminal and app. It must compile
  on Windows; the stub on other platforms hides errors.
- R12. #104's profile block is on its own branch, not in this repo yet. The only claim here is
  that the live path never calls `SandboxHome::new`.

**Launch place (item 2)**
- R13. `Launch`'s fields become private, with a constructor per place and accessors. `Home` still
  carries its own mode, so the removed illegal states are removed within `Launch` only. That limit
  is stated.
- R14. `SessionPlace::root()` returns `sb.root()` on a sandbox and the data dir on a live shell.
  `Scrubber::with_path(lane dir)` and `scrub_names` stay gated on `LiveShell`.
- R15. New test: the live report leaks neither the lane dir, the key nor the worktree name.
- R16. All three clippy configurations are required for this commit, because `smoke_place` is
  `cfg(any(test, feature = "perf"))`.

**Fakes (item 3)**
- R17. The terminal fake takes `live_gate_tests`' values: PID 4321, `START`, `MARKED`. Those are
  the ones the PID-reuse and marker-time checks exercise. The panes are passed in, so the server
  test still asserts one pane. It is `Send + Sync` (atomics or a `Mutex`) with a builder for each
  test's changes.
- R18. The module is declared in `lib.rs` (`#[cfg(test)] mod live_fake;`). Declaring it inside
  `sandbox_server.rs` would hide code after it from the `choke_points` scan.
- R19. The backend-real helper creates the data dir (idempotently) and goes through the real
  `live_smoke_launch`. That makes those tests stricter, since they now get the overlap checks, and
  that is intended.

**New order** (the riskiest, most churning change goes last):
1. `test(gpui-terminal)`: the shared live fake.
2. `test(gpui-backend-real)`: the live home test goes through the real launch.
3. `refactor(gpui)`: the gate lives in the live scope, with `SandboxServer::live`.
4. `refactor(gpui-backend-real)`: one registry view.
5. `refactor(gpui)`: one launch place.

Each commit must build and pass the tests on its own.
