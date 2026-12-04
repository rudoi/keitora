# 008 — perf lease, perf overlay and the `TogglePerf` chord

**Sequential.** After 007; before 009.
Rules: `000-prompt.md`.

## Goal

The perf overlay at parity: a serial app-level lease, the overlay entity with sorting, collapse,
expansion, sparklines, bars and focus-on-click, the Ctrl/Cmd+Shift+P chord, and the rail's `perf` button
emitting an event and showing its pressed state.

## Prerequisites

- 001, 004 and 007 committed. #94 status re-checked: if the diff overlay landed, order it before the
  perf overlay in `body_overlays()`.

## Implementation

Proposal sections "Perf overlay" (Lease, Entity, Rendering, Interactions, Key binding), "Rail changes",
"Shell changes", "Rendering cost", "Tests" (App units, Perf, Render counts, Layers' perf half).
1. `gpui/app/src/perf_lease.rs`: `PerfLease` global, `PerfLeaseGuard`, `init`, one consumer task, 4 s
   renewal, failures ignored; `init` is called next to `updates::init` everywhere.
2. `main.rs`: spawn `mock.scripts(timer)` on the background executor next to the ticker,
   unconditionally, detached; test harnesses spawn it on the test executor.
3. `gpui/app/src/perf_overlay.rs`: `PerfOverlay`, `PerfOverlayEvent`; fixed head outside the scrolling
   rows; sparklines through `canvas` and `PathBuilder::stroke`; tooltips through `Tooltip`; `.cached()`
   by the shell. `RailStore::key_for_resolved` (unit-tested: match, no match, first in display order).
4. `focus/app_overlays.rs`: the `perf` field and `body_overlays()`; `FocusShell`: `TogglePerf` action in
   `gpui_kit::actions!`, `chord!("shift-p")` bound once in `FocusShell`, `toggle_perf`, the
   `FocusSession` handler. `rail.rs`: `RailEvent::TogglePerf`, `RailView::set_perf_open`, the pressed
   style; **remove `UiStub::TogglePerf`**; update `rail_tests.rs` (assert the `Settings` and `AddProject`
   stubs, plus the event test for the perf button).
5. Tests: the two ported `perfLease.test.ts` tests and `renews_every_four_seconds_while_held`,
   `nothing_scheduled_without_a_holder`; every Perf item in the proposal's list including
   `the_lease_subscribes_renews_and_releases` (afterwards `scripts_active()` is false, no GPUI timer
   pending) and the ported `perf.toggle binding` pair in `focus/tests.rs`; the render-count test (ten keys
   typed into a focused pane and its output received re-render neither `BannerStack` nor `PerfOverlay`;
   the overlay re-renders once per sample); the perf half of `help_paints_above_perf_and_below_a_toast`
   is finished in 009.

## Validation

After the tasklist check:
```powershell
cargo test -j 4 -p keitora-ui-backend -p keitora-gpui
cargo clippy -j 4 -p keitora-gpui --all-targets -- -D warnings
cargo clippy -j 4 -p keitora-gpui --all-targets --features keitora-gpui/perf,keitora-gpui/screenshot -- -D warnings
```
Expected: all pass; `present.rs` is untouched (`git diff --stat -- gpui/app/src/present.rs` is empty).

## Commit

```
feat(gpui): add the performance overlay over a serial sampling lease

Co-Authored-By: Claude Opus 5.5 <noreply@anthropic.com>
```
