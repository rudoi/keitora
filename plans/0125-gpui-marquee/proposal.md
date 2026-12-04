# 0125 — the rail title marquee, on a vendored GPUI glyph-animation patch

**Task:** #125. **Branch:** `llm/andrew/keitora/0125-gpui-marquee` from `gpui-poc@2d412eac`.
**Research:** `research/react-marquee.md` (*rm §n*), `research/gpui-animation.md` (*ga §n*).

## Goal

An overflowing lane task title, or branch row, in the rail scrolls the way React's does. Its
motion runs on GPUI's scene-animation path: no view re-renders per frame, and the window
wakes no more often than #91's pulses wake it. Reduced motion shows the static ellipsis. When
no lane is hovered, idle CPU stays at 0%.

## React's behaviour (rm §1)

- **What scrolls:** only a lane's **task title** and its **`⎇ branch`** row. Lane names and
  project names stay ellipsized.
- **When it runs:** only while the lane row is hovered, and not on a disabled lane. On hover
  it starts from the beginning; when the pointer leaves it snaps back.
- **When it applies:** the text overflows, meaning its width is strictly greater than the
  box's.
- **How it moves:** the text is drawn twice, 32 px apart (`MARQUEE_GAP = 32`). It scrolls
  left by `shift = text width + 32`, so each loop joins the next with no visible jump.
- **Timing:**
  - each loop lasts `duration = max(4, shift / 40 / 0.86)` s, rounded to 0.1 s;
  - the first **14 %** of each loop holds still;
  - the remaining **86 %** scrolls at 40 px/s, or slower when the 4 s floor applies;
  - it repeats while hovered.
- **Reduced motion:** a static ellipsis.
- **Tests:** React has none. This slice writes them from the behaviour above.

## Design

### 1. The GPUI patch (ga §3 option A, ADR 0003)

GPUI evaluates `TimedTransformation` on the CPU, in core (`gpui-pre`'s `scene.rs`), before each
present. The DirectX shader already moves and clips mono sprites, so **the platform crate and
the shader don't change**. The patch is to core `gpui-pre` 0.3.14, which means **vendoring that
crate too** (`gpui/vendor/gpui-pre`, `[patch.crates-io]`, and listed in the workspace
`exclude`).

The patch adds three things, all new API. Existing behaviour is unchanged, because the old
paths compute exactly what they did.

- **Timing on `TimedTransformation`** (`elements/svg.rs`):
  - `starting_at(origin: Duration)` sets where its time starts on the app's animation clock;
  - `with_delay(d)` holds at `from` at the start of each cycle;
  - `pose_at(clock)` reads the pose at a given time, for tests;
  - for `t = elapsed - origin`, a reset cycle is `[delay at from][period: from→to]`, repeated,
    and `t < 0` is `from`;
  - with no origin and no delay, `at()` is today's `elapsed % period`.
- **`App::animation_time()`**: the app's animation clock (executor time since the synced
  epoch), so the app can stamp an origin.
- **Animated glyphs:** `Window::paint_animated_text(clip, travel, motion, f)`.
  - It paints `f`'s glyphs as mono sprites, each carrying `motion`.
  - The content mask is widened by `travel` while `f` paints, so neither cull (`line.rs`,
    `scene.rs`) drops the tail.
  - `SpriteAnimation` carries the real clip, which `advance_animations` applies on every
    present.
  - The translation snaps to whole device pixels, so the moving text doesn't blur.
  - Glyphs in the scope render grayscale; ClearType is a follow-up (ga §3). Emoji glyphs
    (polychrome) are not animated: a line containing one paints statically.

**Patch conventions (#91):**
- the diff lives at `perf/gpui-patches/core/0001-timed-glyph-animation.patch`;
- `apply.ps1` takes a per-crate table, `gpui-pre-windows` (the existing `*.patch`) and
  `gpui-pre` (`core/*.patch`), and `-Check` passes for both;
- `gpui/vendor/gpui-pre/PATCHED.md` carries the Apache-2.0 notice and a patch row;
- every changed region is marked `Keitora patch`;
- the README gets the patch, its switch and the upstream-PR intent.

**Kill switch.** The patch itself changes no existing behaviour, so the switch lives in the
app: `KEITORA_GPUI_MARQUEE=off` paints every title statically (ADR 0003 asks for a switch per
behaviour change).

**Vendored size.** The published crate is 8.8 MB, about 5 MB of it `examples/`. The copy
leaves out `examples/` if the crate still builds as a path dependency without it, because
`[[example]]` targets are only built for the crate itself. A prototype check in the first
commit settles this. `apply.ps1` then skips that folder for both rebuild and `-Check`.

### 2. The app (`gpui/app`, `gpui/model`)

- **`gpui/model/src/marquee.rs`** holds the pure rules, ported from React:
  - `overflows(text_w, box_w)`;
  - `plan(text_w) -> MarqueePlan { shift, duration, hold, travel_period }`, with
    `MARQUEE_GAP = 32`, `SPEED = 40`, `HOLD = 0.14` and the 4 s floor, rounded to 0.1 s;
  - `pose(plan, t)` for tests;
  - its tests cover every rule.
- **`gpui/app/src/marquee.rs`** is a small `Element`:
  - it shapes the line and compares its width with its bounds at paint;
  - **static** (fits, reduced motion, the switch is off, or the lane isn't hovered): it paints
    the line ellipsized, as today;
  - **animated:** it paints the line twice, `shift` apart, inside
    `paint_animated_text(bounds, shift, motion)`, where the motion translates from 0 to
    `-shift` over the scroll part of the loop, held for the first 14 %, starting at the
    hover's origin, with `with_max_fps(PULSE_FPS)`.
- **Hover.** Lane hover becomes state: `on_hover` stores the hovered lane key and the
  `animation_time()` at hover in the group view. That costs two re-renders of the group per
  hover, at enter and leave, and none per frame. A disabled lane never animates.
- **Where it applies:** in `lane_card`, the task title and branch rows. Today both are
  `.truncate()`; they become marquee elements.

### 3. Perf (P8)

- With nothing hovered there's no animation in the scene, so idle stays at 0 %.
- While hovered, the window presents at most `PULSE_FPS` (15) times a second. That is the same
  bound as the pulses, as the brief requires.
- 15 fps steps the 40 px/s scroll by about 2.7 px per frame. That's a **departure** from
  React's smooth CSS scroll, taken to keep the pulses' wake budget.
- Measure with the rail suites if the harness starts quickly; otherwise defer.

## Decisions (proposed)

- **D1 — Option A, a core patch.** Options C (platform side channel) and D (SVG text) are
  fragile or lose the hold, phase and font (ga §3). It is the smallest correct change.
- **D2 — Vendor `gpui-pre`**, as ADR 0003 allows: a numbered patch, notices, markers, and
  `-Check` passing.
- **D3 — 15 fps cap**, shared with the pulses (brief).
- **D4 — Hover is state.** Two re-renders per hover, never per frame (P8).
- **D5 — Grayscale while animating; emoji lines stay static.** ClearType for animated text is
  a follow-up.
- **D6 — Kill switch** `KEITORA_GPUI_MARQUEE=off`, plus reduced motion.

## Sequencing

1. Vendor `gpui-pre` as published, then the per-crate `apply.ps1`. No patch yet: a build
   check, plus the examples prototype.
2. The core patch (timing, `animation_time`, animated glyphs) with its unit tests. The
   `.patch`, PATCHED.md and README; `-Check` passing.
3. `gpui/model` marquee rules and their tests.
4. The app element, lane hover state and wiring, with app tests and dark/light screenshots
   (hovered with a fixed pose, via a `--marquee-pose` like `--pulse-pose`).

## Risks

- **Vendoring core** adds about 3.8–8.8 MB of upstream source to the repo. It is excluded
  from workspace lint and tests.
- **Glyph culling and clipping** is the subtle part. Tests cover it: the tail is not culled,
  and the clip is applied after advance.
- **The hover re-render** touches the group view, which #91 optimised; its perf must not
  regress.


## Refine cycle 1: binding revisions

These come from `research/refine-1.md` (1 blocker, 7 majors, 9 minors). They supersede the
sections above where the two conflict.

**Done before the review landed:** stage 1 (vendor `gpui-pre` without `examples/`, a per-crate
`apply.ps1`, `-Check` passing for both crates), `1277fb47`. The build confirms that dropping
`examples/` works for a path dependency.

### The patch

- **R1 (B1). The patch's tests are an integration test** in the vendored crate,
  `tests/keitora_glyph_animation.rs`.
  - It runs with
    `cargo test --manifest-path gpui/vendor/gpui-pre/Cargo.toml --features test-support --test keitora_glyph_animation --target-dir target/vendor-test`,
    which never compiles the lib's broken `cfg(test)` modules.
  - It uses `TestAppContext::build_with_text_system` with a stub text system whose glyphs
    have non-zero raster bounds, so the glyph tests can't pass without checking anything.
  - Test-support accessors are added: `Window::painted_monochrome_sprites()`,
    `painted_subpixel_sprites()` and `advance_scene_animations_to(Duration)`.
  - The README's Tests section names the command.
  - The app's `motion.rs` tests stay as the guard that `at()` is unchanged.
- **R2 (M1). The real clip is stored at insert.**
  - An animated glyph sprite carries the real clip as its `content_mask` from the start.
  - Its cull and ordering bounds are its bounds swept along the translation, intersected
    with the real clip.
  - The widened mask exists only while `f` paints, so line.rs's per-glyph cull keeps the
    tail. It is widened rightwards by `travel` only.
  - So the scene is right before any advance (screenshots, replay), and `advance_animations`
    writes no masks.
- **R3 (M5). ClearType is kept.**
  - `SubpixelSprite` gets the animation slot as well (the existing `pad` slot, a second index
    in `finish`/`advance`/`replay`).
  - The translation snaps to whole device pixels, so the coverage stays valid.
  - A hovered title keeps its weight.
  - Emoji (polychrome) glyphs are not animated: a line with one paints statically, detected
    through `ShapedGlyph::is_emoji` (m7).
- **R4 (m1). The patch names itself.**
  - Core exports `pub const KEITORA_PATCHES: &[&str] = &["core-0001-timed-glyph-animation"]`.
  - The perf report's `env` records it beside the platform patches.
- **R5 (m4, m8). The timing.**
  - `shift = ceil(line width) + 32`, snapped to whole device pixels; the second copy sits at
    that same shift.
  - `overflows` uses `ceil(text) > ceil(box)`.
  - `duration = max(4, shift/40/0.86)` rounded to 0.1 s (tests: 300 → 8.7, 100 → 4.0).
  - The cycle is `[delay 0.14·dur][travel 0.86·dur]` with `Linear` easing. This matches
    `App.css`'s keyframes.
  - The cap stays at `PULSE_FPS` (15), because the least restrictive cap would speed the
    pulses up too. The steps are 3, 3 and 2 px at 1×, an accepted departure.
- **R6 (m9).** Comments and `Keitora patch` markers cite the patch file, never task numbers.

### The app

- **R7 (M4). Only the hovered lane changes.**
  - The marquee element replaces the task title and branch rows only for the hovered,
    available lane, and only when motion is on and the switch isn't off.
  - Every other row keeps its `.truncate()` div, so the rail renders byte-identically
    otherwise and no screenshot or perf baseline moves.
  - The element never ellipsizes: a line that fits paints plainly, an overflowing one
    animates.
- **R8 (M3). Hover is tracked on available lanes only.**
  - `on_hover` is attached only where the lane is available, next to `on_click`, and notifies
    only on a change.
  - Available lanes already re-render on enter and leave through `group_hover`, so the added
    cost is zero renders. Disabled lanes get no handler.
  - Test: an enter, two seconds of clock, then a leave adds exactly the enter and leave
    renders, and nothing while hovered.
- **R9 (M2). A stale hover is cleared.**
  - `hovered` is cleared when its lane is no longer rendered in an expanded group (collapse,
    removal, rename, re-key) and when a drag starts.
  - A key that doesn't match is treated as not hovered.
  - Test: hover, collapse, re-expand; the scene then has no animations.
- **R10 (m3). The switch.** `KEITORA_GPUI_MARQUEE=off` is read once at startup into a
  `Global`, like reduced motion. When off, the new API is never called. It is listed in the
  README's switches table.
- **R11 (M6). Screenshots.**
  - `--marquee-pose <0..1>` with `--marquee-lane <group/lane>` turns motion on (holding the
    pulses at rest), forces the hover on that lane, and paints the held pose **statically**:
    the line at `-pose·shift` in the normal clip, with no patch API.
  - The mock gets an overflowing title and branch where the screenshot flags can name it.
  - These screenshots check the layout; the patch is covered by R1's tests.

### Perf

- **R12 (M7).**
  - **Structural guarantees**, tested:
    - un-hovered rendering is unchanged (R7);
    - no renders while hovered (R8);
    - a hovered marquee's frame interval is exactly `1/PULSE_FPS`;
    - no animation in the scene once the hover goes (R9).
  - **Measured** if the harness starts: `rail-startup-normal`, `rail-startup-large`,
    `rail-live-large`, `rail-idle-reduced`, `rail-idle-pulsing` and `diff`. These cover the
    `paint_glyph` branch for all text.
  - A new `rail-idle-hover` suite is a follow-up. The brief allows deferring perf to the
    orchestrator's quiet pass, and this lane doesn't own the harness's suite list.

### Departures recorded

- An un-hovered overflowing row keeps the ellipsis; React clips without one (m5).
- The scroll steps at 15 fps (R5).
- A press-and-drag leaves the hover, and a wheel scroll with no mouse move doesn't update it
  (m6).


## Refine cycle 2 (verification)

`research/refine-2.md` raised no blockers. Applied:

- the `[[test]]` entry, with `--locked` on the test command;
- a test-support switch so tests can force subpixel text, with the ClearType tests;
- the widened mask pushed straight onto the stack;
- swept bounds for glyphs only, through replay too;
- unanimated subpixel glyphs carrying `NONE`;
- a leave that clears only its own lane.

**Coordination:** the per-crate patch layout `perf/gpui-patches/<crate>/NNNN-*.patch` is agreed
with the lane doing the accessibility patches. The core patch is
`perf/gpui-patches/gpui-pre/0001-timed-glyph-animation.patch`, and `apply.ps1` rows are
`{Name, Patches, Leave}`.

## Implementation notes

**Commits:**
- vendored core: `1277fb47`;
- model rules: `e02c5b61`;
- core patch: `8bcb7cb4`;
- app: `dec9e6dd`;
- quality fixes: `bae8e5e6`.

**Patch tests:** 7 integration tests run over a rasterizing stub text system:
- still text unchanged;
- the tail kept with the real clip;
- moving before a present without a render;
- start time and hold;
- the old pose path unchanged;
- subpixel glyphs moving;
- still subpixel glyphs carrying no animation.

The app's pulse tests guard `at()` as well.

**App tests:**
- the model rules;
- the switch words and the motion;
- `--marquee-pose` and `--marquee-lane` parsing;
- hover tracked and cleared;
- an overflowing title running at `1/PULSE_FPS` with no group render over 2 s;
- collapse, re-expand after the pointer left, and an unavailable lane each stopping it;
- reduced motion and the switch keeping titles still.

**Screenshots:** `screenshots/mq-dark.png` and `mq-light.png`, of
`--marquee-pose 0.4 --marquee-lane my-game/main`, checked by eye. The held title is scrolled
and clipped to its box; every other lane is unchanged.

**Perf:** deferred to the orchestrator's quiet pass, because other lanes run GPUI builds in
parallel. The structural guarantees are tested (above).

## Quality pass: outcomes

`/code-review high` found 3 important issues and 3 nits. A combined `/simplify` review
followed.

**Fixed:**
- **Stale hovers:** a hover on a lane that collapses, disappears or stops being available is
  dropped in `set_props`, and only available lanes run a marquee. Tests cover collapse then
  re-expand after the pointer left, and an unavailable lane.
- **Rows kept in their box:** a hovered row that fits, or that has an emoji, paints clipped
  to its box.
- **The patch's paint limits:**
  - the widened mask keeps the parent's top and bottom;
  - the API is documented as translation-only and plain-glyphs-only.
- **Screenshots:**
  - a held marquee seeds the mock's task title, which removes the render-time title
    override;
  - it ignores the off switch;
  - it fails clearly when the lane has no task.
- **Simplifications:**
  - hover is tracked only while marquees run;
  - `HeldMarquee` holds `SharedString`s;
  - the marquee tuple is a named struct;
  - the model's unused `offset()` is gone.

**Skipped, with reasons:**
- **Shared `BoxGlyphs` test stub across the two crates:** it would add more test API to the
  patch.
- **A shared env-flag helper with reduced motion:** different words, and different
  semantics.
- **One animation shared by a call's glyphs:** about 200 pose computations at 15 fps is
  cheap, and per-glyph animations keep the scene's replay unchanged.
- **A `kind` enum in place of `glyph`/`subpixel`, and folding `pose_at`/`ends`/`snaps`:**
  cosmetic churn in the patch.
- **`--marquee-pose` and `--marquee-lane` as one option:** the pair check is already tested.
