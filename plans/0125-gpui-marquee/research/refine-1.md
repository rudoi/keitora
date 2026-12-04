# Refine 1: adversarial review of the marquee proposal

Read-only review of `proposal.md` against the published crates (`R` =
`~/.cargo/registry/src/index.crates.io-*/gpui-pre-0.3.14`), the vendored
`gpui/vendor/gpui-pre-windows`, and `gpui/app/src`. Severities: **blocker** (the plan can't
be carried out as written), **major** (wrong result or a missed cost), **minor**.

Note: the worktree has uncommitted stage-1 work (`gpui/vendor/gpui-pre/` with no
`examples/`, plus the `Cargo.toml` and `Cargo.lock` edits). Where it matters, this review
points at that work, but it reviews the proposal.

## Confirmed claims (no action)

- `TimedTransformation` has the fields and `at()` the research describes (R `src/elements/svg.rs:375-385`,
  `482-522`). `at` is `pub(crate)`. `Easing` derives `Eq` (`:340`).
- `advance_animations` runs on the CPU in core, right before every present
  (R `src/scene.rs:118-128`; `src/window.rs:2081`, `2096`, `3101-3104`). `synced_animation_epoch` is
  `pub(crate)` (R `src/app.rs:979`).
- Both culls exist: line.rs checks the glyph against `window.content_mask()`
  (R `src/text_system/line.rs:727-731`), and scene.rs drops a primitive with empty `clipped_bounds`
  (R `src/scene.rs:226-228`, `543-547`). `with_content_mask` always intersects
  (R `src/window.rs:4597`). `paint_glyph` hard-codes `unit()` and `NONE` (R `src/window.rs:5346-5364`).
- Mono sprites are transformed and then clipped in screen space by DirectX
  (`gpui/vendor/gpui-pre-windows/src/shaders.hlsl:126-130`, `1279-1281`; subpixel uses the
  same vertex shader, `:1299-1300`), by Metal (`gpui-pre-apple-0.3.14/src/shaders.metal:684-686`)
  and by wgpu (`gpui-pre-wgpu-0.3.14/src/shaders.wgsl:1391,1395`). The platform crates don't change.
- `replay()` carries mono-sprite animations through cached views (R `src/scene.rs:285-304`). It
  re-inserts the *paint-time* primitive (from `paint_operations`, which `advance` never mutates) along
  with a copy of the `SpriteAnimation`. A per-animation clip therefore survives replay. A cached view is
  reused only at the same bounds, so absolute clips stay valid.
- `[patch.crates-io] gpui-pre` reaches every consumer. `gpui-kit` (`Cargo.toml:275-277`),
  `gpui-base` (`:99-101`) and the vendored `gpui-pre-windows` (`Cargo.toml` `dependencies.gpui`,
  `=0.3.14`) all pin `=0.3.14`, which the path crate satisfies. The lock change is only the dropped
  `source` and `checksum` (uncommitted `Cargo.lock` diff). The vendored crate's own `Cargo.lock` is
  ignored for a path dependency.
- Dropping `examples/` is safe for the *dependency* build. All 47 `[[example]]` targets carry an
  explicit `path` (R `Cargo.toml:98+`). Cargo stats target files only when it infers paths, and it
  never builds a dependency's examples, tests or benches. `build.rs` doesn't reference `examples/`.
- With patch 0001, the marquee interacts with frame demand exactly as the pulses do. The window gets a
  frame every vblank while any animated sprite is in the rendered scene, and presents at the cap
  (R `src/window.rs:1996-1999`, `2064-2068`, `2105-2130`; `gpui/FRICTION.md:1150-1153`). The interval
  is recomputed only on draw (R `src/window.rs:3928`), so the re-render on hover leave stops the demand.
  The Goal's claim, "wakes no more often than the pulses", holds. What "wake" means here is vblank-rate
  `WM_PAINT` (about 3% of a core with pulses, `FRICTION.md:1141-1145`), not 15/s.

## Findings

### B1 — blocker: the core patch's unit tests can't be run where the plan puts them
- **Claim:** "The core patch … with its unit tests". The research puts them in `#[cfg(test)]` in
  `svg.rs`/`window.rs`.
- **Evidence:**
  - `cargo test --manifest-path gpui/vendor/gpui-pre/Cargo.toml` compiles every `#[cfg(test)]` module
    in the lib. Two of them fail to build:
    - `src/svg_renderer.rs:546-555` does `include_bytes!("../../../assets/fonts/…")`, a path outside
      the crate that resolves to `gpui/assets/`, which doesn't exist;
    - `src/platform.rs:3681-3690` does `include_bytes!("../examples/image/…")`, and `examples/` is the
      folder being dropped.
  - Even with a building test target, the default test platform uses `NoopTextSystem`, whose
    `glyph_raster_bounds` is zero (R `src/platform.rs:1729-1731`, `src/platform/test/platform.rs:131-139`).
    `paint_glyph` then inserts nothing (R `src/window.rs:5328`). So "the tail is not culled", "glyphs
    carry an animation" and "clip after advance" would pass vacuously. The app's tests run on the same
    Noop system (`gpui/app/src/rail_tests.rs:3`).
- **Fix (binding):**
  - Put the patch's tests in an **integration test** inside the vendored crate,
    `tests/keitora_glyph_animation.rs`, run with
    `cargo test --manifest-path gpui/vendor/gpui-pre/Cargo.toml --features test-support --test keitora_glyph_animation --target-dir target/vendor-test`.
    It links the non-test lib, so the broken `cfg(test)` modules aren't compiled.
  - Build the context with `TestAppContext::build_with_text_system` (R `src/app/test_context.rs:161`)
    and a stub `PlatformTextSystem` whose raster bounds are non-zero.
  - Add `#[cfg(any(test, feature = "test-support"))]` accessors in the patch:
    `painted_monochrome_sprites()` (beside `painted_quads`, R `src/window.rs:3276`) and
    `advance_scene_animations_to(Duration)`.
  - Add the command to the README's Tests section.
  - Keep `motion.rs:255-430` running as the regression guard for "old `at()` unchanged".

### M1 — major: the clip only becomes correct after `advance`, so screenshots and tests show text spilling past its box
- **Claim:** "`SpriteAnimation` carries the real clip, which `advance_animations` applies on every
  present."
- **Evidence:** until advance runs, each glyph's `content_mask` is the widened mask (clip + travel).
  Some paths never call advance:
  - `render_to_image` renders `rendered_frame.scene` (R `src/window.rs:3256-3259`);
  - `screenshot.rs:396-400` only calls `draw` and then `render_to_image`;
  - any test that reads the scene after `draw`.

  The widened `clipped_bounds` also become the layer's ordering bounds (R `src/scene.rs:235`). The
  tail's bounds then reach hundreds of px into the pane to the right, which costs extra batches.
- **Fix (binding):** store the **real** clip on the sprite at insert, and stop writing masks in
  advance.
  - Give `insert_animated_sprite` cull and ordering bounds of
    `swept(bounds, from→to translation) ∩ real clip` instead of `sprite.clipped_bounds()`. For a pure
    translation that's 10 lines.
  - Keep the widened mask only so that line.rs's per-glyph cull passes. Widen rightward by `travel`
    only, not with `dilate`.
  - The scene is then correct before any advance, replay is unchanged, and the ordering bounds stay
    inside the box.

### M2 — major: a stale hover keeps the marquee and frame demand running with no pointer over the lane
- **Claim:** "`on_hover` stores the hovered lane key … in the group view."
- **Evidence:** `on_hover`'s state is per-element (R `src/elements/div.rs:3242-3290`). If the row stops
  being painted while hovered, no leave ever fires. That happens when:
  - the group is collapsed by a click on its header;
  - the lane is removed or renamed;
  - the group re-keys;
  - a drag starts. `update_hover` also needs `has_mouse_down == None` and no active drag
    (`div.rs:3271-3275`).

  The view keeps `hovered = Some(key)`. If the lane is painted again later, it animates un-hovered and
  keeps the window at vblank wakes (the idle-CPU goal fails).
- **Fix (binding):**
  - Clear `hovered` in `set_props` when the key no longer names a rendered lane of an expanded group,
    and on collapse and on drag start.
  - Treat a key that doesn't match as not hovered.
  - Test: hover a lane, collapse and re-expand its group, then check the scene has no animations
    (`animation_frame_interval() == None`).

### M3 — major: the re-render accounting is wrong, and it also touches the rail
- **Claim:** "costs two re-renders of the group per hover."
- **Evidence:**
  - The lane card's `group_hover` (`group.rs:1630-1635`) already `cx.notify`s the group on every
    enter and leave of an available lane (R `src/elements/div.rs:2981-2999`).
  - `notify` marks **every ancestor view** dirty (R `src/window.rs:2563-2574`), so the `RailView`
    re-renders too.
  - The new state's notify coalesces into the same frame: the marginal cost is **zero renders** on
    available lanes.
  - On a disabled lane (no `group_hover`), an `on_hover` would add two group *and* rail renders per
    pass for nothing.
- **Fix (binding):**
  - Attach `on_hover` only when `ok` (`group.rs:1588`, next to `on_click`). Notify only on change, as
    `board/row.rs:140-176` does.
  - State in D4 that the cost is unchanged for available lanes.
  - Test: across an enter, 2 s of clock and a leave, the group's `renders()` grows by exactly the
    enter and leave renders, and there are no renders while hovered.

### M4 — major: making *every* task and branch row a custom element is needless risk
- **Claim:** "Today both are `.truncate()`; they become marquee elements," and the element "paints
  the line ellipsized, as today" when static.
- **Evidence:**
  - The element would have to reproduce GPUI's truncation and ellipsis, which `StyledText` does in
    layout, and keep every screenshot pixel-identical.
  - It would shape at paint on every cached-group miss and every scroll. That cost is why #100 cut
    measurement (rm §3.2, V9), and it is visible in `rail-startup-*` and `rail-live-large` draw p50
    (rm §3.7).
- **Fix (binding):**
  - Keep the `.truncate()` divs. Swap in the marquee element **only** for the hovered,
    available lane's two rows, and only when the clock exists (no reduced motion, switch on).
  - The element never needs an ellipsis. If the line fits it paints plainly; if it overflows it
    animates.
  - Un-hovered rendering stays byte-identical, so no screenshot or perf baseline moves.

### M5 — major: grayscale on hover makes the title's weight flicker
- **Claim:** D5, "Grayscale while animating".
- **Evidence:**
  - The scope is active only while hovered, so the title and branch switch from ClearType to grayscale
    at hover enter and back at leave. Rail text is normally `SubpixelSprite` (ga §2;
    R `src/window.rs:5369-5387`).
  - The animation id slot already exists as `pad` in `SubpixelSprite`. The shader shares the vertex
    path (`shaders.hlsl:1299-1300`). With integer device-pixel snapping, ClearType coverage stays valid
    (ga §3).
  - The cost is about 30 lines: the `pad` slot, a second index in `finish`/`advance`/`replay`
    (R `src/scene.rs:291`, `327-333`, `118-128`).
- **Fix (binding):** do ClearType in this patch. Alternatively, if D5 stays, add a dark/light
  screenshot pair (hovered vs. not) to the evidence and record the flicker as an accepted departure.

### M6 — major: the `--marquee-pose` plan doesn't work as written
- **Evidence:**
  - Screenshots force reduced motion unless `--pulse-pose` is given
    (`main.rs:312-313`: `(true, pose) => pose.is_none()`), which would make the marquee static.
  - Nothing hovers in a screenshot (rm §3.8).
  - No fixture title overflows the ~214 px box (`gpui/backend/fixtures/normal.json:73-113`,
    `scenario.rs:399-405`).
  - An animated scene in `render_to_image` hits M1.
- **Fix (binding):**
  - `--marquee-pose <0..1>` also turns motion on (`reduce = pulse_pose.is_none() && marquee_pose.is_none()`).
    It then holds the pulses at rest so they're deterministic.
  - It sets a `HeldMarquee` global that **forces the hover** on a named lane (`--marquee-lane group/lane`)
    and paints the held pose **statically**: the line at `-pose·shift`, inside the normal clip, with no
    patch API used.
  - Add an overflowing fixture title and branch, or a `--demo` row. Validate it in `cli.rs` the way
    `:911` does.
  - State that this screenshot checks the layout, not the patch. The patch is covered by B1's tests.

### M7 — major: the perf plan isn't binding
- **Claim:** "Measure with the rail suites if the harness starts quickly; otherwise defer."
- **Evidence:**
  - P8 requires that no baseline worsens by more than 10% (`plans/gpui-poc-completion.md:143`).
  - Vendoring core changes the hot `paint_glyph` path for *all* text: a new branch per glyph.
  - No suite hovers (rm §3.7).
- **Fix (binding):**
  - Run `rail-startup-normal`, `rail-startup-large`, `rail-live-large`, `rail-idle-reduced`,
    `rail-idle-pulsing` and `diff` (heavy text), with the patch on and with
    `KEITORA_GPUI_MARQUEE=off`.
  - Add a `rail-idle-hover` measurement: `--live-perf` with a forced hover, as in M6, on an
    overflowing lane and no pulses. Gate it on group renders/s ≤ 1 and presents/s ≤ 16, and report
    CPU.
  - Deferral needs the user's sign-off at the review gate.

### m1 — minor: the patch must be named in reports (ADR 0003)
The ADR says "Release builds must name which patches they include." `debug_state` lists only the
platform crate's `PATCHES` (`gpui/vendor/gpui-pre-windows/src/frame_demand.rs:35`). **Fix:** export
`pub const KEITORA_PATCHES: &[&str]` from core and have the perf `env` merge it. Name it
`core-0001-timed-glyph-animation`, so it doesn't collide with the platform crate's `0001-…`.

### m2 — minor: `apply.ps1` and the docs
- `apply.ps1` copies the whole registry crate (`apply.ps1:49`). For core it must delete `examples/`
  from `$out` before the patch and `-Check`.
- The platform loop globs only `$Here\*.patch` (`:58`), so `core/` patches won't leak into it.
- The uncommitted vendored copy still has `.cargo-ok`, which `apply.ps1:51-54` strips, so `-Check`
  will fail until it is removed.
- Update the "fresh machine" help (`apply.ps1:13-15`) to comment out **both** `[patch]` entries.

### m3 — minor: the kill switch
ADR 0003 asks for a switch only "where it changes behaviour", so an app-level switch is enough,
provided "old paths unchanged" is guarded (B1, `motion.rs` tests).
- Read `KEITORA_GPUI_MARQUEE` once at startup into a `Global`, as `main.rs:309` does for reduced
  motion, not per paint.
- "off" means no call into the new API, so the switch fully isolates the patch.
- List it in the README Switches table.

### m4 — minor: transcribing the timing
- React's `shift` is `scrollWidth` (an integer) + 32. Use `ceil(line.width)` + 32, as
  `board/card.rs:300-328` does, and the strict `>` against the box width, ceil'd too.
- At fractional DPI, a snapped translation of a non-integer device shift jumps at the wrap. Snap
  `shift` to whole device pixels and place copy two at that same shift.
- `toFixed(1)` vs Rust rounding: test 300 → 8.7, 100 → 4.0, and avoid .x5 boundaries.
- "86% at 40 px/s" holds only before rounding. Assert `shift / (0.86·dur)` ≈ 40 ± rounding.
- The proposal's `[delay][period]` cycle with `delay = 0.14·dur` and `period = 0.86·dur` matches the
  keyframes `0%,14% → 0; 100% → -shift` (`App.css:502-510`), and the wrap is invisible thanks to copy
  two. This is correct.

### m5 — minor: an un-hovered overflowing row differs from React
React shows the ticker row clipped **without** an ellipsis (rm §1.4, `App.css:474-492`). The proposal
keeps the ellipsis. Record that as a deliberate departure (it is the better look).

### m6 — minor: hover gaps against CSS `:hover`
- `on_hover` reports a leave on press-and-move and during drags (`div.rs:3271-3275`), so clicking
  while dragging slightly restarts the marquee.
- A wheel scroll with no mouse move doesn't update hover.

Note both. Optionally drive hover from the `LANE_GROUP` hitbox in a capture `MouseMoveEvent`, as
`group_hover` does (`div.rs:2988-2997`).

### m7 — minor: emoji and `⎇`
- `is_emoji` = a color font with a color glyph (`gpui/vendor/gpui-pre-windows/src/direct_write.rs:1436-1437`).
  If `⎇` falls back to Segoe UI Emoji, **every** branch row would stay static.
- Detect emoji in the element through `ShapedGlyph::is_emoji` (pub, R `src/text_system/line_layout.rs:57`,
  reached through `ShapedLine`'s `Deref`).
- Add a Windows smoke check that `⎇ feature/x` animates.

### m8 — minor: 15 fps judder
At 1× scale, 40/15 ≈ 2.67 px per frame snaps to 3, 3, 2 px steps. At 144 Hz, 66.7 ms is 9.6 vblanks,
so presents alternate between 9 and 10 vblanks. The departure is already noted. Add the measured
steps to the evidence. Don't raise the cap: "the least restrictive limit wins" (R `svg.rs:467-470`),
so a higher cap would speed up the pulses as well.

### m9 — minor: AGENTS.md
`Keitora patch` markers and code comments must cite the patch file, never `#125`, `#91` or
"Stage N". The proposal's own phrasing (`#91 caching`) must not leak into comments.

## Simpler alternatives checked

- **A child view per marquee with `with_animation`, so no patch.** This doesn't help. A child's
  `notify` marks its ancestors dirty (R `src/window.rs:2566-2573`), so the group and the rail
  re-render at 15 fps while hovered. That backs D1.
- **A new `Easing` variant for the hold.** `Easing` is `Copy + Eq` (`svg.rs:340`), so a
  `HoldThenLinear { hold_permille: u16 }` variant could replace `with_delay`. It saves about 10 lines,
  but a per-instance `origin` is still needed (hover restarts at 0). Either is acceptable. Prefer the
  variant if it keeps `at()`'s structure untouched.
- **Avoiding the widened mask.** The app can call `paint_glyph` (it's pub) per shaped glyph and skip
  line.rs's cull. The scene cull still needs the swept-bounds change from M1. With that change the
  widened mask is optional. Either keep the mask for line.rs only (M1), or paint the glyphs directly
  and drop it.
- **Opportunity, not required:** with core now vendored, the pacer fix that FRICTION calls "in
  `gpui-pre` itself and not done" (`FRICTION.md:1150-1153`) becomes possible. Keep it out of this
  patch.
