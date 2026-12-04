# 002 — frames on demand on Windows

**Goal.** An idle window gets no frames: idle CPU under 1% (P8), with no frame lost on any path that
relied on the next vblank. Proposal D4, V2, V4, V5.

**Prerequisites.** 001 committed. The prototype on `prototype/demand-vsync` (`eaf8bd5`) has a
working first version: `gpui/vendor/gpui-pre-windows/src/frame_demand.rs`, the edits in
`window.rs` / `platform.rs` / `gpui_windows.rs`, the `[patch.crates-io]` entry, and
`scripts/rustfmt-staged.mjs` + the `package.json` lint-staged change. Start from it
(`git checkout prototype/demand-vsync -- gpui/vendor Cargo.toml Cargo.lock package.json
scripts/rustfmt-staged.mjs`), then complete it. Drafts of the patch-set README and `apply.ps1` are
in the orchestrator's scratchpad (paths given in the brief).

## Implementation

1. **Frame sources (V2)**, all in the vendored crate, each marked `// Keitora patch:`:
   - `WindowsWindow::schedule_frame` / `frame_waker` request (prototype).
   - `WindowsWindow::draw` (a present) requests one more frame (the macOS rule).
   - `draw_window`'s re-entrant deferral branch (`events.rs`, `try_begin_draw` failed) requests.
   - DirectManipulation: give `DirectManipulationHandler` (and its event handler) the window's
     `Arc<FrameDemand>`; request on `on_pointer_hit_test` when a touchpad contact is set, on every
     `OnViewportStatusChanged` whose `current` is not `READY`, and on every `OnContentUpdated`.
   - Vsync loop: hidden or minimized windows (`!IsWindowVisible || IsIconic`) don't consume their
     demand and don't count as active; when the thread wakes from a park with demand, it
     invalidates immediately (no `wait_for_vsync` on that iteration, `signal_at` None).
   - `LINGER` stays 250 ms as a backstop; `PARK_TIMEOUT` 1 s; `KEITORA_GPUI_VSYNC=always` keeps
     upstream's loop.
   - Counters: global atomics for `WM_PAINT`s handled (`draw_window` entries that drew) and presents
     (`draw` calls). `WindowsPlatform::debug_state` returns `{"keitora_patches":
     ["0001-demand-driven-vsync"], "vsync": "demand"|"always", "paints": n, "presents": n}`.
   - Unit tests in `frame_demand.rs` for every pure decision (wants_frame, linger, the env switch,
     hidden windows not counting, park/immediate decision as a pure fn).
2. **Carrying the patch (D4, V5):** `gpui/vendor/gpui-pre-windows/` with `LICENSE-APACHE` and a
   short `PATCHED.md` (upstream crate/version, the patch list, the Apache-2.0 notice that files were
   modified); `perf/gpui-patches/0001-demand-driven-vsync.patch` generated with
   `git diff --no-index` against the registry source (paths rewritten to `a/…`/`b/…` relative to
   the crate root), `perf/gpui-patches/README.md`, `perf/gpui-patches/apply.ps1` (rebuild, and
   `-Check` that compares ignoring CR); root `Cargo.toml`: `[patch.crates-io]` entry and
   `gpui/vendor/gpui-pre-windows` added to `exclude`; ADR-0003 gets one line naming
   `perf/gpui-patches/` as now in use. Run `apply.ps1 -Check` and make it pass.
3. **App side:** every perf report's `env` gets `gpui_patches` and `vsync` from
   `cx.debug_state()["platform"]` (absent off Windows: record `null`). The live report adds
   `live.presents_per_s` and `live.paints_per_s` from the platform counters over the live window
   (info). Harness: `Check::Eq("env.vsync", "demand")` on every mock suite (Windows only: the
   harness is Windows-only today; keep it so); `rail-idle-pulsing` gains `live.presents_per_s`
   (info) and the check `live.presents_per_s >= 10` (today's re-rendered pulses also present at
   about 15/s, so it holds before and after stage 003); the `group_renders_per_s <= 1` check
   arrives with stage 003.
4. **Vendored tests once:** `cargo test --manifest-path gpui/vendor/gpui-pre-windows/Cargo.toml
   -j 4 --target-dir target/vendor-test frame_demand` and record the result in `perf.md`.

## Validation

- Workspace builds; `cargo fmt --all --check`; clippy (the vendored crate is excluded, so it is not
  linted, but it must compile without new warnings in `cargo build`).
- `pwsh scripts/gpui-perf.ps1 --only 'rail-idle-reduced,rail-idle-pulsing,rail-drag,focus-typing-mock,focus-smoke-mock,rail-startup-normal,board' --runs 3 --no-confirm`:
  idle-reduced under 1%; typing, smoke, drag, startup and board not worse beyond the gate.
- A manual run of the plain app (`target/release/keitora-gpui.exe --view focus`, killed by its own
  PID after) to confirm it paints, resizes, and responds to hover and clicks; and with
  `KEITORA_GPUI_VSYNC=always`. Record in `perf.md`.

## Commit

`perf(gpui): frames on demand on Windows, so an idle window costs nothing`
