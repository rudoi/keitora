# Refine 2: can R1-R12 be built as written?

Read-only check of the "Refine cycle 1: binding revisions" against the vendored core
(`V` = `gpui/vendor/gpui-pre/src`) and `gpui/app/src`. Severities: **blocker**, **major**
(the plan as written gives a wrong or vacuous result), **minor**. Note: the worktree already
has uncommitted patch work in `V/app.rs` (`animation_time`, :2489-2494) and `V/elements/svg.rs`
(`starting_at`, `with_delay`, `with_pixel_snap`, `ends`, `pose_at`, and a delay/origin
branch in `at()` that keeps the old fast path). Findings 9 and 8 cover it.

## Confirmed (patch points)

- **R1.** `TestAppContext::build_with_text_system(dispatcher, fn_name, Arc<dyn PlatformTextSystem>)`
  is public (`V/app/test_context.rs:161-180`). `TestDispatcher::new(seed)` is exported
  (`V/platform.rs:178`) and `test-support` exports the `test` module (`V/gpui.rs:91-94`).
  - The stub can wrap `NoopTextSystem` (public, `V/platform.rs:1669-1677`) and override only
    `glyph_raster_bounds`; Noop's returns zero (`:1729-1731`).
  - Noop's `rasterize_glyph` returns `raster_bounds.size` with no bytes, and that is enough:
    the test window's `HeadlessAtlas` ignores bytes (`V/platform.rs:1965-1990`).
  - Trait methods the stub must provide (`V/platform.rs:1631-1666`): `add_fonts`,
    `all_font_names`, `font_id`, `font_metrics`, `typographic_bounds`, `advance`,
    `glyph_for_char`, `glyph_raster_bounds`, `rasterize_glyph`, `layout_line`, and
    `recommended_rendering_mode`. The rest have defaults.
  - Noop's `layout_line` marks non-BMP chars `is_emoji` (`glyph.0 == 2`), which gives a free
    emoji fixture.
  - To read the scene, call `window.draw(cx).clear(cx)`, as `screenshot.rs:397` does. That
    swaps into `rendered_frame` (`V/window.rs:3921-3929`). **Don't** use
    `VisualTestContext::draw` (`test_context.rs:1050-1074`): it paints `next_frame` only and
    never swaps, so `painted_*` would read the old frame.
  - Put the new accessors beside `painted_quads` (`V/window.rs:3268-3281`).
  - The test window's scale factor is 2.0 (`V/platform/test/window.rs:145`). Fractional DPI
    goes through `simulate_window_scale_factor_change` (`test_context.rs:546`).
- **R5.**
  - `at()` is `V/elements/svg.rs:483` (uncommitted diff, around :530).
  - Elapsed time is `executor.now() - synced_animation_epoch` (`V/window.rs:3101-3104`;
    epoch `V/app.rs:979`, `:1015`).
  - `with_max_fps` is `svg.rs:471`. `Scene::animation_frame_interval` takes the min over
    animations (`V/scene.rs:106-116`). It is cached after each draw (`V/window.rs:3928`) and
    read by the pacer (`:1996-1999`).
  - Advance runs after every draw and on present-only frames (`:2080-2081`, `:2096`).
- **R7/R8 caching.** The rail draws `GroupView` cached. Reuse needs the same bounds and mask
  (`V/view.rs:545-546`). Hover already re-renders the group through `group_hover`'s notify
  (`V/elements/div.rs:2981-2999`), so a hover-only swap of one lane's rows is safe. The
  `Cache` (`group.rs:298-308`) keeps labels, not elements.

## Findings

1. **major — R1's command can't find the test.** The crate has `autotests = false`
   (`gpui/vendor/gpui-pre/Cargo.toml:22`) and declares only `[[test]] action_macros`
   (`:286-288`). Without a target, `--test keitora_glyph_animation` fails with "no test
   target named …".
   - **Fix:** the core `.patch` adds a `[[test]] name = "keitora_glyph_animation"` entry. This
     works because `apply.ps1` copies the registry `Cargo.toml`, so `-Check` covers the hunk.
   - Add `--locked` to the command. Otherwise a resolve can rewrite
     `gpui/vendor/gpui-pre/Cargo.lock` and `-Check` drifts. The crate has no
     dev-dependencies, so the test may use only `gpui` and its normal dependencies.

2. **major — R3's ClearType path can't be exercised in tests.** `TestWindow::is_subpixel_rendering_supported()`
   returns `false` (`V/platform/test/window.rs:512-514`), and `paint_glyph` checks it first
   (`V/window.rs:5371-5374`). So `painted_subpixel_sprites()` is always empty, and every
   subpixel assertion passes without checking anything.
   - **Fix:** in the patch, add a test-support toggle on `TestWindow`, exposed like
     `simulate_window_scale_factor_change` (`test_context.rs:541-548`, `:1036-1039`).
   - With it, run each glyph test in both modes.

3. **major — the app-side guarantees in R9 and R12 are vacuous under Noop.** App tests use
   `NoopTextSystem` (`rail_tests.rs:3`), so `paint_glyph` inserts no glyph sprite
   (`V/window.rs:5327`). These checks therefore pass whatever the code does:
   - "a hovered marquee's frame interval is exactly `1/PULSE_FPS`";
   - "hover, collapse, re-expand: no animations".

   There is also no public way to read the interval: `scene_animation_interval` is a private
   field (`V/window.rs:1297`).
   - **Fix:**
     - export the raster stub under `test-support` (for example `gpui::RasterTestTextSystem`),
       so the integration test and the app share it;
     - add `Window::scene_animation_interval() -> Option<Duration>` to R1's accessor list;
     - build the few marquee app tests with `build_with_text_system`. Layout widths still come
       from Noop's `layout_line`, so rail geometry is unchanged.
   - "No renders while hovered": tests have no frame loop. Assert
     `window.simulate_next_frame(cx) == 0` (`V/window.rs:3108-3116`) as well as `renders()`.

4. **major — R2: the widened mask can't come from `with_content_mask`.** It always intersects
   with the current mask (`V/window.rs:4591-4605`), and the rail's scroll and row masks are
   already in the current mask. Widening through it would be clipped back, and line.rs would
   cull the tail (`V/text_system/line.rs:730-731`).
   - **Fix:** in `paint_animated_text`, take `real = clip ∩ content_mask()` at entry. Then push
     `content_mask()` with only its right edge moved by `travel` straight onto
     `content_mask_stack`, and pop it after `f`.
   - Keep the scope (the real mask snapped with `cover_bounds`, as `snapped_content_mask` does
     at `:3740-3744`, plus the motion) in a window field that `paint_glyph` (`:5291-5366`)
     reads. `paint_glyph` then uses the real mask as `content_mask` and routes to the animated
     insert.

5. **major — R2: the swept bounds must live inside the scene's insert, and only for glyphs.**
   - `insert_animated_sprite` (`V/scene.rs:91-101`) is shared by the SVG pulses
     (`V/window.rs:5528-5533`) and `replay` (`V/scene.rs:286-297`).
   - With the real clip stored, a tail glyph's at-rest `clipped_bounds()` (`:543-547`) is
     empty, so `try_insert_primitive` drops it (`:226-228`). That happens on every cached-view
     replay if the swept bounds come from the caller.
   - **Fix:**
     - add a glyph flag (or kind) to `SpriteAnimation` (`:1097-1103`);
     - compute `swept = from-pose bounds ∪ to-pose bounds` (`transform_bounds`, `:1020`, via
       `ends()`, already added) `∩ content_mask` inside the insert, only when the flag is set;
     - pass it to a new `try_insert_primitive_with_bounds` that uses it for the cull (`:226`),
       the layer join (`:235`) and the `BoundsTree` insert (`:246-247`).
   - The pulses keep `clipped_bounds()` byte-for-byte.
   - `insert_layer_part` (`:199-216`, native-view layers only) recomputes `clipped_bounds()`.
     The rail paints no native views, but note it in the patch.

6. **major — R3: `SubpixelSprite.pad` is 0 today, and 0 is a valid animation index.**
   `paint_glyph` writes `pad: 0` (`V/window.rs:5346-5347`). If `replay`, `finish` or
   `advance` read `pad` as an animation id, every ordinary ClearType glyph binds to
   animation #0. Its `sprite_index` would then be overwritten by subpixel indices
   (`V/scene.rs:327-333`).
   - **Fix:**
     - change the field to `animation: SpriteAnimationId`. It is `repr(transparent)` u32
       (`:1076-1093`), so the layout is unchanged and the HLSL reads `uint pad`
       (`shaders.hlsl:1255-1263`, `:1299`);
     - write `NONE` at `:5346`;
     - store which vector each animation indexes, and add the subpixel loop to `finish`
       (`:327-333`), a branch to `advance` (`:120-129`) and an arm to `replay` (`:291`).
   - Nothing outside core constructs `SubpixelSprite` (the platform crate only sizes it,
     `directx_renderer.rs:91`).

7. **major — R8: a leave must clear only its own lane.**
   - One `MouseMove` runs every lane's listener (`div.rs:3273-3283`). On a fast move, B's
     enter can land before A's leave, and a plain `hovered = None` then kills B's hover.
   - **Fix:** on leave, `if hovered == this key { clear }`.
   - The handler needs the group: `Hooks` only holds the rail (`group.rs:146-149`). Add
     `WeakEntity<GroupView>` (from `cx.weak_entity()` in `render`, `:565`) to `Ctx`
     (`:430-438`) or `Hooks`.
   - Attach `.on_hover` on `body` inside lane_row's `if ok` branch (`:1588-1593`), and stamp
     `cx.animation_time()` there.

8. **minor — R3/R5 snapping.**
   - Snap the **matrix** translation (`translation` is pub, `V/scene.rs:941-943`) after
     `into_matrix` in `advance`, using `animation.scale_factor`. Don't snap `pose.translate`
     before it: `into_matrix` adds and then subtracts `center·sf` (`svg.rs:325-337`), which
     leaves float error. Snap the swept `to` end the same way.
   - Place copy two at `round(shift·sf)/sf`, computed from device integers. Then copy two's
     glyph origins quantize to the same subpixel variants as copy one's (`V/window.rs:5302-5313`).

9. **minor — R5 in-flight `at()`.** The uncommitted branch is right:
   - `t < 0` returns `from`;
   - the cycle is `delay + period`;
   - with no origin and no delay, the delta is computed as before.

   Note in the proposal that the 15 fps presents keep running through the 14 % hold, because
   the animation stays in the scene.

10. **minor — R4 placement.**
    - Export `KEITORA_PATCHES` from `V/gpui.rs`. The app reaches it as
      `gpui_kit::KEITORA_PATCHES` through gpui-kit's glob (`gpui-kit-0.11.0/src/lib.rs:101`).
    - Record it as a separate key, such as `gpui_core_patches`, in `env_fields`
      (`platform_frames.rs:27-33`), not through the platform's `debug_state`
      (`gpui-pre-windows/src/platform.rs:606-616`), which is `null` off Windows and in tests
      (`platform_frames.rs:114-118`).
    - Update `perf.rs:506-507` and the suite fixture (`perf/src/suites.rs:584`) only if a gate
      should check it.

11. **minor — departure m6 is half wrong.** `on_hover` re-checks at paint under a stationary
    pointer (`div.rs:690-691`, `:3263-3271`). A wheel scroll moves the group's bounds, so the
    cached reuse misses (`view.rs:545`), the group repaints, and the leave fires.
    - **Fix:** drop "wheel scroll" from the departures. Keep press-and-drag (`div.rs:3263`,
      `:3279`).

12. **minor — R9 lives in one place.**
    - `set_props` (`group.rs:511-515`) clears `hovered` when `!expanded`, when `dragging`, when
      the lane name is gone, or when the lane isn't `Available`.
    - The group's key never changes (`:418-421`), so "re-key" means a new view. That case
      needs no code.
    - `dragging` is set only on the dragged group. That's enough, because the pointer has
      already left any other group's lane.

13. **minor — R7: swap the child, not the row.**
    - Keep each row div: height, line height, size, colour, `MONO_FONT` and branch
      `opacity(0.9)` (`group.rs:1657-1681`).
    - Replace only `.truncate().child(text)` with `.overflow_hidden().child(marquee)`. The text
      style is inherited at paint, so heights and fonts can't drift.
    - Record that a hovered overflowing **emoji** line (painted statically, with no ellipsis)
      loses its ellipsis on hover.

14. **minor — R2: the scope affects every primitive, not just glyphs.** Inside the widened
    scope, underlines, strikethroughs, `paint_emoji` and backgrounds that `ShapedLine::paint`
    issues (`line.rs:697-722`, `733-739`) would get the widened mask and paint past the box.
    - **Fix:** document `f` as glyphs-only and make the element check `is_emoji` first.
      Better: have `paint_emoji` and the decorations use the real mask while the scope is
      active.

15. **minor — R11 wiring.**
    - Use `reduce = pulse_pose.is_none() && marquee_pose.is_none()` (`main.rs:312-313`). When
      `pulse_pose` is `None`, set `HeldPulse(PulsePose::Rest.level())` at `:321-323`.
    - Validate like `cli.rs:911`: `--marquee-pose` needs `--screenshot` and `--marquee-lane`,
      without `--reduced-motion`.
    - Don't edit `normal.json`: it feeds the other screenshots and tests. Mutate the mock at
      startup instead, only when `--marquee-lane` is given:
      - `MockBackend::edit_task_title` exists (`backend/src/mock.rs:2749`);
      - add a small branch setter beside it.
    - The capture must `fail()` if the lane isn't rendered (its group isn't expanded) or
      doesn't overflow. Otherwise a static-looking PNG passes silently.

## New breakage introduced by the revisions

- Findings 5 and 6 are the only regressions to existing behaviour: pulse ordering bounds, and
  every cached ClearType glyph. Both need a test in `keitora_glyph_animation.rs`:
  - an un-animated subpixel glyph survives `replay` with no animation;
  - an animated SVG's ordering bounds are unchanged.
- R1's command also needs the `[[test]]` hunk (finding 1). Without it, stage 2's gate can't
  run.
