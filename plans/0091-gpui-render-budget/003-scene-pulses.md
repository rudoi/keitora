# 003 — rail pulses in the scene

**Goal.** No group re-renders for a pulse. The work dots, the header's needs-input ring and the
needs-input status block animate as scene sprites (`svg().with_timed_transformation`), phase-locked
on GPUI's shared clock; the window's frame loop is the only pulse clock. Proposal D1–D3, V1, V3,
V6, V7, V13.

**Prerequisites.** 002 committed. Read `gpui/app/src/motion.rs`, `gpui/app/src/group.rs`
(`work_dot`, `wait_ring`, `status_block`, `lane_row`, `GroupView::render`, `Cache`),
`gpui/app/src/assets.rs`, `gpui/app/src/focus/pane.rs` (`overlay`, the spinner), GPUI's
`elements/svg.rs` (`with_timed_transformation`, `TimedTransformation`, `Easing`).

## Implementation

1. **`motion`:** a pure `PulseSpec { period, from_alpha, to_alpha }` per kind: work dot (1.8 s,
   1 → 0.4), block/ring shape (1.6 s, 1 → 0.55), block/ring glow (1.6 s, 0 → 1); and
   `timed(spec) -> TimedTransformation` (`TimedTransformation::new(period)
   .from(Transformation::alpha(from)).to(Transformation::alpha(to)).alternate()
   .with_easing(Easing::EaseInOut).with_max_fps(PULSE_FPS)`). Test: sampling the GPUI pose curve's
   math (re-implemented in the test from GPUI's documented `alternate` + quadratic ease) against
   `pulse_level` agrees within 0.015 at 0, ¼, ½, ¾ of the period, and the ends/peak are exact.
   Remove `driver`, `idle`, `levels`, `levels_now`, `Levels`, `PulseEpoch` and their tests; keep
   `pulses()`, `block_pulses`, `reduced_motion`, `ease_in_out`, `pulse_level`, `lerp` as long as
   something uses them (the board's one-shot row pulse uses `pulse_level`/`lerp` and its own
   driver; keep what it needs, moving it into `board/row.rs` if `motion` no longer needs it).
2. **Assets** (`assets.rs`): static `keitora/pulse/dot.svg` (filled circle), `dot-glow.svg`
   (blurred circle for the work dot's `6px` glow), `ring.svg` (the 8 px dot), `ring-edge.svg` (the
   `0 0 0 2px` ring), `ring-glow.svg` (the `11px 1px` peak glow); and generated
   `keitora/pulse/block-{w}x{h}.svg` / `block-glow-{w}x{h}.svg` (rounded rect radius 6, and its
   `11px 1px` glow), produced by `AssetSource::load` from the path, with a parse test and a test that
   the SVG text is what the shape needs. Glows: `filterUnits="userSpaceOnUse"`, viewBox padded by at
   least 3σ, σ = blur / 2 (V6). All shapes are opaque black; colour comes from `text_color`.
3. **`group.rs`:** under motion (`!cx.reduce_motion()` and the element pulses), each pulsing element
   renders a `relative` box of its normal size holding absolutely positioned `svg()` children: the
   glow sprite (laid out at the padded size, centred, so its box covers the glow) under the shape
   sprite, each with `.with_timed_transformation(motion::timed(..))` and `text_color` set to the
   current colour (the stale block's 0.5 opacity applies through the element opacity). The block's
   Ctrl-hint digits stay as text above. Under reduced motion, or when the element doesn't pulse, the
   existing static quads draw exactly as today. `Ctx.levels` goes; `GroupView::render` loses the
   `with_animation` wrapper (V13: update tests whose ids passed through it). The group's `Cache`
   keeps `pulses` only if something still needs it (the counters/report).
4. **Pane spinner** (`focus/pane.rs` `overlay`): `svg().with_timed_transformation(
   TimedTransformation::rotation(900 ms, Transformation::default()).with_max_fps(30.0))`; GPUI
   already draws it static under reduced motion. This is the overlay, not the feed or paint path;
   add one line to the plan's coordination section in `perf.md`.
5. **Harness:** `rail-idle-pulsing` gains `Check` `live.group_renders_per_s <= 1` (add a
   `Check::AtMost` if there is none, with a test).
6. **Tests (`/tdd`, headless, `MockBackend`, fixed metrics):**
   - a group with pulses (normal scenario: a waiting lane and working dots) renders once and not
     again after advancing the executor 5 s with motion on (`renders()`); before this change the same
     test would see dozens;
   - under motion each pulsing element exposes its sprite ids (`ids::pulse_*`), and under reduced
     motion it exposes the static element and no sprite ids;
   - `painted_quads()` under motion has no glow quad at a pulsing block's bounds, and under reduced
     motion has it;
   - the selected lane's block never gets sprites; the spinner's element exists under both motion
     settings.
7. **Screenshot gate (V6):** add a perf/screenshot-only way to capture the pulses at a fixed pose:
   a `--pulse-pose peak|rest` screenshot flag that renders the pulsing elements at a static
   `Transformation::alpha` of the given pose (so screenshots stay deterministic) and compare with
   today's static glow screenshots, dark and light, `--scenario normal --view rail`. Look at them;
   if the blurred glow is visibly wrong (clipped, too faint, banded), switch the glow SVGs to a
   radial gradient and look again. Save the PNGs under `gpui/results/screenshots/` only if that
   folder already holds committed screenshots; otherwise describe them in `perf.md`.

## Validation

- Tests and clippy as in `000-prompt.md`.
- `pwsh scripts/gpui-perf.ps1 --only 'rail-live-large,focus-live-large,rail-idle-pulsing,rail-idle-reduced' --runs 3 --no-confirm`:
  `group_renders_per_s` falls from ~152 to the tick-driven rate; `rail-idle-pulsing` presents ≥ 10/s
  with ≤ 1 group render/s.
- A plain visual run (`--view rail --scenario normal`) to see the pulses move; record it in `perf.md`.

## Commit

`perf(gpui): animate the rail's pulses in the scene instead of re-rendering groups`
