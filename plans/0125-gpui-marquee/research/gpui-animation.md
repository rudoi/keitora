# Research: GPUI scene animation, and what a text marquee needs

Read-only survey of the published crates Keitora builds against. Paths below are relative to
each crate's root in cargo's registry (`~/.cargo/registry/src/index.crates.io-*/`):

- `gpui-pre-0.3.14`: core GPUI, used as `gpui` (`gpui/app/Cargo.toml:78`). 170 files, 8.8 MB
  (`src/` 98 files / 3.6 MB / ~109k Rust lines; `examples/` 59 files / 5.0 MB).
- `gpui-kit-0.11.0`: `pub use ::gpui::*` (`src/lib.rs:101`), so `gpui_kit::TimedTransformation`,
  `Easing` and the rest are core's types. Nothing to patch here.
- `gpui-pre-windows-0.3.14`: Windows platform + DirectX renderer, already vendored at
  `gpui/vendor/gpui-pre-windows` (28 files, 693 KB). It depends on `gpui-pre = "=0.3.14"`.

**Headline:** scene animation is entirely a **core (`gpui-pre`)** feature. The window
rewrites the sprite's `TransformationMatrix` and color on the CPU before each present. The
DirectX renderer only re-uploads the instance buffers and ignores the animation id. A new
timing mode (start time, delay, hold) and animated glyphs both need a **core** patch. The
platform crate can't do it cleanly (see option C).

---

## 1. How `TimedTransformation` works today

### API (`gpui-pre/src/elements/svg.rs`)

- `Svg.transformation: Option<TimedTransformation>` (svg.rs:21).
  `with_transformation` wraps a static `Transformation` (svg.rs:69-72).
  `with_timed_transformation` (svg.rs:83-86) says the SVG "is painted once. On later frames
  the window moves it in the scene it already has".
- `struct TimedTransformation` (svg.rs:375-385) has these fields: `period`, `from`, `to`,
  four per-channel `Easing`s (scale, translation, rotation, alpha), `alternate: bool` and
  `min_frame_interval: Option<Duration>`.
  - `new(period)`, `rotation(..)`, `from`, `to`, `with_easing`, `with_*_easing` and
    `alternate()` are at svg.rs:387-465.
  - `with_max_fps(f)` (svg.rs:471-476) sets `min_frame_interval = 1/f`.
  - `is_animated()` (svg.rs:403) is true when `period != 0 && from != to`.
  - **`at(elapsed)` (svg.rs:482-522)** is the whole evaluator:
    `delta = (elapsed % period) / period`. With `alternate` it becomes
    `1 - |2·delta - 1|`. Each channel is then lerped through its easing.
- `enum Easing` (svg.rs:341-354): `Linear`, `Quadratic`, `EaseInOut`, `EaseOutQuint` and
  `Heartbeat`. Heartbeat is the only one that returns to `from` within one pass.
- `Transformation { scale, translate, rotate, alpha }` (svg.rs:236-241).
  `into_matrix(center, scale_factor)` (svg.rs:323-336) yields
  `T(center+translate)·R·S·T(-center)`. For a translation-only pose the center cancels, so
  the result is a pure translation by `translate·scale_factor`.

### Into the scene

- `Svg::paint` (svg.rs:157-221) works as follows:
  - If the transformation is animated **and `!cx.reduce_motion()`**, it builds
    `SpriteAnimation::new(timed, center, scale_factor)`.
  - The sprite is inserted at the `from` pose. Under reduced motion it is drawn statically
    at `from` (svg.rs:159-168).
- `Window::paint_animated_svg` (window.rs:5469-5530, `pub(crate)`) rasterizes the SVG to an
  atlas tile and builds a **`MonochromeSprite`** whose `transformation` is the `from`
  matrix. Its `content_mask` is `snapped_content_mask()`, the current clip.
  - With an animation it calls `scene.insert_animated_sprite(sprite, animation)`.
- `MonochromeSprite` (scene.rs:1063-1072) has
  `order, animation: SpriteAnimationId, tile, bounds, content_mask, color, transformation`.
  - `SpriteAnimationId(u32)` (scene.rs:1079-1093) "fits the sprite's existing padding and
    leaves the instance layout unchanged; renderers ignore it". In HLSL the same slot is
    `uint pad` (windows `src/shaders.hlsl:1256-1264`).
- `struct SpriteAnimation` (scene.rs:1095-1121, `pub(crate)`) holds
  `transformation, center, scale_factor, base_color, sprite_index`.
- `Scene` (scene.rs:52-67) holds `animations: Vec<SpriteAnimation>`.
  - `insert_animated_sprite` (scene.rs:89-100) sets `sprite.animation = index` and keeps the
    animation only if the sprite survived clipping (`try_insert_primitive` returns `false`
    for an empty clipped bounds, scene.rs:206-209).
  - `finish()` (scene.rs:306-335) sorts sprites and then re-learns each animation's
    `sprite_index` (scene.rs:327-333).
  - `replay()` (scene.rs:285-304) carries animations through cached-view replays. That
    covers **only** `MonochromeSprite` (scene.rs:291-295).

### Per-frame evaluation: core, on the CPU

- `Scene::advance_animations(elapsed)` (scene.rs:118-128) loops over the animations and runs
  `pose = transformation.at(elapsed)`. It writes
  `sprite.transformation = pose.into_matrix(..)` and
  `sprite.color = base_color.opacity(pose.alpha)`.
- `Window::advance_scene_animations` (window.rs:3101-3104) computes
  `elapsed = background_executor().now() - cx.synced_animation_epoch`. This is one
  app-wide clock origin (`app.rs:978-979`, set at app.rs:1015) and is `pub(crate)`. Nothing
  public exposes it.
- The frame callback calls it right before every present:
  - after a draw: `draw(); advance_scene_animations(); present()` at window.rs:2080-2082;
  - present-only: window.rs:2093-2097.
- `present()` (window.rs:4018-4032) calls `platform_window.draw(&rendered_frame.scene)`.
- Platform side: `DirectXRenderer` re-uploads `scene.monochrome_sprites` (and the other
  vecs) on every draw (windows `src/directx_renderer.rs:676-698`). The HLSL
  `monochrome_sprite_vertex` (shaders.hlsl:1275-1291) applies
  `sprite.transformation`. `subpixel_sprite_vertex` simply calls it (shaders.hlsl:1299-1300).
  **No timing logic exists in the platform crate.**

### Clipping of moved sprites

`distance_from_clip_rect_transformed` (shaders.hlsl:126-130) transforms the vertex and then
measures it against `content_mask` through `SV_ClipDistance`. So a translated sprite is
clipped **in screen space** by its content mask. That is exactly what a marquee box needs.
The sampler is `D3D11_FILTER_MIN_MAG_MIP_LINEAR` (directx_renderer.rs:1063), so a fractional
translation blurs a glyph. Snap the offset to whole device pixels.

### Frame demand

- `Scene::animation_frame_interval()` (scene.rs:105-115) returns the minimum of the
  animations' `min_frame_interval`, `None` when nothing animates, and zero when an animation
  has no fps cap.
- After each `draw()` the window stores it in `scene_animation_interval` (window.rs:3928-3929,
  field at window.rs:1295-1297). **It is only recomputed on a draw, not per present.**
- Frame callback (window.rs:1990-2050):
  - `has_frame_demand` includes `scene_animation_interval.is_some()`.
  - While animation is the *only* demand, `min_frame_interval = max(throttles, animation
    interval)` (window.rs:1996-1999).
  - `frame_pacer.should_defer` skips frames inside that interval, calls `schedule_frame()`
    and `wake_platform()` to retry, and records `AnimationFrameRateLimit`
    (window.rs:2004-2047).
  - Otherwise `needs_present` is true while animations exist (window.rs:2064-2068).
  - After a frame it re-arms with `schedule_frame()` / `wake_platform` while
    `scene_animation_interval.is_some()` (window.rs:2105-2128).
- **With patch 0001 (demand-driven vsync):** the re-arm is a "request" (`schedule_frame` and
  `frame_waker`), so the vsync thread keeps invalidating the window every vblank while any
  animated sprite is in the rendered scene. Each vblank runs GPUI's frame callback. Most of
  those defer cheaply, and a present happens at most `max_fps` times a second. The window
  never parks while a marquee (or pulse) is on screen, **including during a marquee's
  holds**, because the pose doesn't change but the interval stays `Some`. The pulses already
  pay this cost (`PULSE_FPS = 15`, `motion.rs:35`). A marquee adds no new interaction with
  0001, but an always-running marquee means the window is never idle while an overflowing
  title is visible.

## 2. How text is painted

- `ShapedLine::paint` → `paint_line` (`text_system/line.rs:528`) runs inside
  `window.paint_layer` (line.rs:546; `paint_layer` at window.rs:4965-4972).
- Per glyph (line.rs:725-753), the glyph is **culled unless
  `max_glyph_bounds.intersects(window.content_mask())`**, then
  `window.paint_glyph(..)` or `paint_emoji(..)`.
- `Window::paint_glyph` (window.rs:5291-5367):
  - It quantizes the origin to a subpixel variant (4 horizontal variants), rasterizes into
    the atlas, and sets `bounds` from the integer origin.
  - It sets `content_mask = snapped_content_mask()` (window.rs:3740-3744).
  - `should_use_subpixel_rendering` (window.rs:5369-5387) chooses between:
    - **`SubpixelSprite`** (ClearType). On Windows `is_subpixel_rendering_supported` is
      `true` (windows `src/window.rs:908`), and DirectWrite recommends `Subpixel` when the
      system setting is on (`direct_write.rs:188-198`). The keitora app doesn't override the
      text rendering mode, so **rail text is usually `SubpixelSprite`s**.
    - **`MonochromeSprite`**, otherwise, with `animation: NONE`.
  - Both kinds are inserted with `transformation: unit()`.
- `SubpixelSprite` (scene.rs:1129-1139) has the same layout as `MonochromeSprite`, with
  `pad: u32` where mono has `animation`. The platform crate never touches `.pad`.
- `paint_emoji` (window.rs:5398-5450) inserts a `PolychromeSprite` (scene.rs:1150-1160). That
  type has **no transformation field**.
- Clip culling happens at two points, and both matter for a marquee:
  1. `paint_line` skips glyphs outside the current content mask (line.rs:730-731).
  2. `Scene::try_insert_primitive` drops primitives whose
     `transform_bounds(bounds) ∩ content_mask` is empty (scene.rs:206-209, `clipped_bounds`
     at scene.rs:543-547).

  So if the title is painted inside its real clip box, **the overflowing tail is never in
  the scene** and can't be scrolled into view. A marquee must paint with a mask widened by
  the travel distance and apply the real clip separately.
- `with_content_mask` (window.rs:4591-4605) always *intersects* with the parent mask. Only
  core can push a wider mask (`content_mask_stack` is private).
- Layer ordering: a layer's draw order comes from the union of its primitives' clipped
  bounds (scene.rs:157-169). A widened mask makes the text's ordering bounds larger. That is
  harmless: things painted later still sort above it, and the shader clip keeps the pixels
  inside the real box.

**Can a transformation be attached to glyph sprites today?** No. `paint_glyph` hard-codes
`TransformationMatrix::unit()` and `SpriteAnimationId::NONE`. `insert_animated_sprite` and
`SpriteAnimation` are `pub(crate)`, and the app can't reach `window.next_frame.scene`.

## 3. Patch options

### A. Animated glyphs inside a paint scope (core `gpui-pre`) — **recommended**

The patch adds a timing extension to `TimedTransformation`, a window scope that makes every
glyph painted in it an animated sprite, and a per-animation clip.

| File (gpui-pre) | Change | ~Lines |
|---|---|---|
| `src/elements/svg.rs` | `TimedTransformation` gains `delay: Duration`, `hold: Duration` and `origin: Duration` (start on the animation clock), plus `with_delay`, `with_hold` and `starting_at(Duration)`. `at()` maps `elapsed - origin` through a timeline (see below) instead of `elapsed % period`. A `pub fn pose_at(&self, clock: Duration) -> Transformation` serves the app (hover pause). Optional `snap_translation` / `with_pixel_snap()`. | 60-80 |
| `src/scene.rs` | `SpriteAnimation` gains `clip: Option<ContentMask<ScaledPixels>>`. `advance_animations` writes `sprite.content_mask = clip` when it is set and rounds the matrix translation to whole device pixels when snapping. | 20-30 |
| `src/window.rs` | A field `glyph_animation: Option<(TimedTransformation, ContentMask<ScaledPixels>)>`. It is set by a new `pub fn paint_animated_text(&mut self, clip: Bounds<Pixels>, travel: Pixels, motion: TimedTransformation, f)`, which:<br>• computes `real = clip ∩ current mask`;<br>• pushes the *unintersected* widened mask `clip` grown by `travel` onto `content_mask_stack`, so neither cull drops the tail;<br>• sets the field, runs `f`, and restores both.<br>In `paint_glyph` (window.rs:5316, 5344-5364), when the field is set it forces `subpixel_rendering = false` and calls `insert_animated_sprite(sprite, SpriteAnimation::new(motion, ..).with_clip(real))`. | 50-70 |
| `src/app.rs` | `pub fn animation_time(&self) -> Duration` (`executor.now() - synced_animation_epoch`) so the app can stamp a start time and compute poses. Using the executor clock keeps it test-driven. | 5 |
| tests (svg.rs / window.rs `#[cfg(test)]`) | Timeline maths, glyph sprites carry an animation, the tail isn't culled, the clip is applied after advance, and replay keeps the animation. | 100-150 |

The core change is about **140-190 lines plus about 120 lines of tests**. Nothing changes in
`gpui-pre-windows`, because the shader already transforms and clips mono sprites.

**Timeline for `at()`** (non-alternate = reset, alternate = ping-pong), with
`t = elapsed - origin`:
- `t < 0`: the pose is `from`.
- reset cycle: `[delay at from][period: from→to][hold at to]`, then repeat. The delay is the
  start-of-cycle hold, and the reset is a jump back to `from`.
- alternate cycle: `[delay at from][period: from→to][hold at to][period: to→from]`, then
  repeat (the delay serves as the hold at `from`).

Easing applies only within the travel segments, so `Linear` gives constant speed. An
optional `repeat: Option<u32>` that holds at the end after N cycles adds about 10 lines.
For it to stop frame demand, see "idle" below.

**The app side** is a small custom `Element` in `gpui/app` of about 100-150 lines:
- it shapes the title with `window.text_system().shape_line`;
- at paint it compares `line.width` against `bounds.width`;
- if the title fits, or motion is reduced, it paints statically with the ellipsis;
- otherwise it calls `window.paint_animated_text(bounds, overflow, motion, |w| line.paint(..))`,
  where `motion` is a translation from `0` to `-overflow` with
  `period = overflow / speed`.

The overflow decision happens at paint, so there's no extra render or layout feedback.

Two costs come with this option:

- **Grayscale text.** Forcing mono keeps the patch small. A moving ClearType glyph is wrong
  anyway: subpixel coverage is rasterized for one position. But the marquee title renders
  grayscale even while it holds, next to ClearType neighbours. Supporting `SubpixelSprite`
  as well means adding the same `animation` slot to it (rename `pad`, add a second vec
  index in `finish`/`advance`/`replay`), about 30 more lines in core. The platform crate
  references neither field, so it is unaffected. If the offset is snapped to whole device
  pixels, ClearType stays correct while moving, so this is a reasonable follow-up.
- **Emoji** (`PolychromeSprite`) have no transformation. Inside the scope they would stay
  put. Either skip them (paint the line statically if it contains emoji) or move them by
  rewriting `bounds.origin` in `advance_animations`, which needs a side index (about 25
  lines). Lane titles are branch/worktree names, so skipping is fine to start.

### B. Scene-level timed offset for a clipped layer (core `gpui-pre`)

The idea is `push_layer_with_offset(motion, clip)`: every primitive inserted while the layer
is open is moved on each present by rewriting its `bounds.origin` and setting its
`content_mask` to the clip. This works for quads, underlines and polychrome sprites too,
because every shader clips by `content_mask`, so no shader change is needed.

The cost is that only mono sprites have an id slot. Quads, shadows, underlines, paths and
polychrome sprites would each need a side table that maps insertion to final index after
`finish()` sorts them (scene.rs:306-325), plus replay support for every kind.

Estimate: **250-350 lines in `scene.rs`/`window.rs`**, plus tests. It is more general (it
could move a whole chip) but is over-built for a title marquee. The vendoring cost is the
same as A.

### C. Platform-only side channel (`gpui-pre-windows` only; no core vendoring)

The idea:
- the app registers marquee boxes in a global inside the platform crate
  (`gpui_windows::marquee::set(rects, timing)`, in device pixels);
- `DirectXRenderer::draw` copies `scene.monochrome_sprites` / `subpixel_sprites` into a
  scratch vec;
- sprites whose `content_mask` equals a registered widened mask get a translation and the
  real clip.

Frame demand has to come from a dummy animated SVG kept in the scene, for example a
transparent `TimedTransformation` sprite with `with_max_fps`.

About 100-150 lines in the platform crate (renderer + new module) plus about 150 in the app.
It's fragile:
- sprites are matched by mask equality;
- a global is shared across windows;
- the app can't widen the mask past the parent clip (`with_content_mask` intersects), so
  tails that run past the rail's own clip are still culled by core
  (line.rs:730, scene.rs:206);
- the dummy sprite is a hack;
- there's no macOS/Linux story.

It is cheaper to vendor, but this option is not recommended.

### D. Zero-patch fallback (for comparison)

Render the title as an SVG `<text>` (`svg().data(..)` + `with_timed_transformation`
translate + `alternate` + `EaseInOut`). That gives a ping-pong that "dwells" at the ends
because of the easing, with no real hold, no start delay, and a phase locked to the app
clock. The text is rasterized by resvg, with no hinting, no ClearType and possible font
mismatches. This only works as a stopgap.

### What vendoring core costs

- `[patch.crates-io] gpui-pre = { path = "gpui/vendor/gpui-pre" }` covers `gpui/app`,
  `gpui-kit` and `gpui-pre-windows`, because all three pin `=0.3.14`. Add the path to
  `exclude` in the root `Cargo.toml` (as at line 22).
- Size: the whole crate is **170 files / 8.8 MB**. Without `examples/` it is about 110 files
  / 3.8 MB. However:
  - `Cargo.toml` declares 47 `[[example]]` targets (`autoexamples = false`);
  - `src/platform.rs:3690` `include_bytes!`s an example image (test code);
  - `src/svg_renderer.rs:554-555` `include_bytes!`s fonts from outside the crate (test
    code).

  Dropping `examples/` therefore needs a build check first. Keeping the published crate
  intact keeps `apply.ps1 -Check` simple.
- `perf/gpui-patches/apply.ps1` is hard-coded to one crate (`$Crate`, `$Version`, `$Vendor`
  near the top). It needs a per-crate loop, for example patches named
  `core-0001-*.patch` / `windows-0003-*.patch` or one subfolder per crate (about 30-40
  lines).
- `README.md` and a new `gpui/vendor/gpui-pre/PATCHED.md` need updating. Add a
  `Keitora patch` marker to each changed region, plus the Apache-2.0 notice per ADR-0003.
- The vendored crate's tests run with
  `cargo test --manifest-path gpui/vendor/gpui-pre/Cargo.toml` (heavy, about 109k lines).

## 4. Time base, phase and easing

- The time base is the **single app-wide `synced_animation_epoch`** (app.rs:979):
  `at(elapsed % period)`, the same as `Animation::repeat_synced` (animation.rs:403-406).
  There is **no per-sprite start time or phase**: `SpriteAnimation` stores no origin, and
  `at` takes only the global elapsed time. Every animation with the same period is
  phase-locked, which is why all pulses beat together.
- Easing options: `Linear`, `Quadratic`, `EaseInOut`, `EaseOutQuint` and `Heartbeat`, set per
  channel, plus `alternate()`. Nothing holds, delays or runs once.
- **Pulses have no per-sprite phase.** `PulseClock` (motion.rs:166-197) is either:
  - `Scene`: `timed(spec)` on the shared clock (motion.rs:156-163, `.alternate()
    .with_easing(EaseInOut).with_max_fps(PULSE_FPS)`); or
  - `Held(level)`: a static `Transformation::alpha(..)` for deterministic screenshots
    (`--pulse-pose`).

  `pulse_clock` (motion.rs:181-189) returns `None` under reduced motion. "Phase" in
  motion.rs only means a position within the period (`pulse_level`, motion.rs:103-108).
- A marquee **needs** a per-instance start. Otherwise a title that starts overflowing (on
  rename or resize) jumps in mid-scroll, and every title scrolls in lockstep. Option A's
  `origin` field fixes this. The app stamps `start = cx.animation_time()` when a title
  starts overflowing or changes, and keeps it in lane UI state across re-renders.
  Re-rendering with the same `origin` is seamless; re-stamping restarts the marquee.

## 5. Recommendation

**Option A: a core `gpui-pre` patch** (vendor `gpui-pre 0.3.14` next to the existing
`gpui-pre-windows` copy, as a new numbered patch).

1. **Timing.** `TimedTransformation::{starting_at, with_delay, with_hold, pose_at}` plus
   `App::animation_time()`.
2. **Glyphs.** `Window::paint_animated_text(clip, travel, motion, f)`. It widens the mask by
   the travel distance (so the tail survives both culls), makes glyphs mono animated sprites,
   and `SpriteAnimation.clip` restores the real clip on each advance. Snap the translation to
   whole device pixels so linear sampling doesn't blur.
3. **App.** A marquee `Element` in `gpui/app` (shape, measure, paint static or animated) and
   `motion.rs` constants (speed in px/s, delay, hold and `MARQUEE_FPS` of about 30).

This is about 150-190 core lines plus tests. Nothing changes in `gpui-pre-windows` or the
shader. A follow-up can add ClearType support (+~30) and stop frame demand once a finite
marquee ends: recompute `scene_animation_interval` after `advance_animations` when every
animation is past its last cycle (+~15 in window.rs/scene.rs, which also helps the idle cost
under patch 0001).

**Reduced motion** is a render-time choice, like the pulses: `pulse_clock(cx) == None`
means the static, ellipsized title with no animation in the scene, so no frame demand.
Core's svg path checks `cx.reduce_motion()` at paint, and the marquee element should do the
same.

**Hover pause.** The pose lives in the scene, so pausing needs a re-render. These are the
re-renders over a hover:

| Event | What renders |
|---|---|
| Hover enter | One re-render of the lane row. The app computes `pose = motion.pose_at(cx.animation_time())` and paints a static translated line (`paint_animated_text` with a zero-length motion, or a plain offset + clip). It remembers `paused_at = animation_time - origin`. |
| Hover leave | One re-render that resumes with `origin = now - paused_at`. |

That is **two row renders per hover**. Rows with `.hover(..)` styles already trigger a
refresh on hover, so the extra cost should be small. That is unverified for the lane row;
check it in `group.rs`. While paused nothing animates, so the
marquee adds no frame demand. Keep `origin` in lane-keyed UI state so that unrelated
re-renders (store updates) don't restart the scroll.
