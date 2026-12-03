# Research: the React lane marquee and where it lands in GPUI

Read-only survey for the GPUI marquee port. Paths are repo-relative; `file:line` refers to the
tree at `2d412eac`.

## 0. Headline facts

- **The lane *name* never scrolls.** In React the name row is a plain CSS ellipsis
  (`src/App.css:445-452`, `.lane-name { white-space: nowrap; overflow: hidden;
  text-overflow: ellipsis }`). The marquee applies to **two lane rows only**: the active
  task's title and the `⎇ branch` label (`src/components/rail/Lane.tsx:311-312`).
- **Project names never scroll** either (no marquee in `ProjectGroup.tsx`; the GPUI header
  name is `.truncate()`, `gpui/app/src/group.rs:770-784`). The header subtitle path uses a
  start ellipsis (`group.rs:1032-1040`, `text_ellipsis_start()`).
- **It only moves while the lane row is hovered** (CSS gate), and never under reduced motion.
- **No React test covers it.** There is no vitest file for `Marquee`/`Lane.tsx` (see §2).

## 1. The React marquee, exactly

### 1.1 Component — `src/components/rail/Lane.tsx`

- Header comment: `Lane.tsx:39-45` — "render it twice and run a continuous wrap-around
  marquee; the loop is seamless because the track scrolls left by exactly one copy + gap.
  Text that fits sits still. Shared by the active-task title and the git-branch label … both
  scroll on hover identically."
- Constant: `Lane.tsx:46`
  ```ts
  const MARQUEE_GAP = 32; // px of empty space between the repeated copies
  ```
- `function Marquee({ text, outerClassName })` at `Lane.tsx:48-101`:
  - refs: `outer` (the clipping box, `outerClassName` = `lane-task` | `lane-branch`) and
    `copy` (the first text copy) — `:49-50`.
  - `reduceMotion = usePrefersReducedMotion()` — `:51`.
  - state `shift` (px travelled per loop; `0` = static) — `:52`.
  - **Measurement** (`useEffect`, deps `[text, reduceMotion]`, `:54-73`):
    - reduced motion → `setShift(0)` and no observer (`:55-58`).
    - `textWidth = copy.scrollWidth` (intrinsic text width, `:63-65`; comment explains
      `offsetWidth` would report the card width in the static state).
    - `setShift(textWidth > outer.clientWidth ? textWidth + MARQUEE_GAP : 0)` — `:66-67`.
      Strictly greater: text exactly as wide as the box does not scroll.
    - Runs once on mount, then on every **`ResizeObserver`** callback on `outer` (`:69-72`).
      It does not observe the copy, so a late font load alone wouldn't re-measure.
  - `animate = shift > 0` — `:74`.
  - **Timing** (`:75-82`): CSS custom properties on the track
    ```ts
    "--lane-task-shift": `${shift}px`,
    "--lane-task-dur": `${Math.max(4, shift / 40 / 0.86).toFixed(1)}s`,
    ```
    Comment: "Scroll at a steady ~40px/s (the 14% settle is on top), so every line reads at
    the same pace regardless of length. Only runs on hover (gated in CSS)."
  - **DOM** (`:83-99`): `<span outer><span class="lane-task-track [ticker]"
    style=vars><span class="lane-task-copy" ref=copy style={marginRight: 32 when
    animating}>{text}</span>{animate && <span class="lane-task-copy" aria-hidden>
    {text}</span>}</span></span>`. The second copy only exists while overflowing, and is
    hidden from assistive tech.
- Uses: `Lane.tsx:311` `{task && <Marquee text={task.title} outerClassName="lane-task" />}`
  and `:312` `{ok && act?.branch && <Marquee text={`⎇ ${act.branch}`}
  outerClassName="lane-branch" />}`. The branch row only shows on an available lane.
- Name tooltip is placed on the name only "so the tooltip never sits over the task line's
  marquee" — `Lane.tsx:183-184`.

### 1.2 Reduced-motion hook — `src/lib/usePrefersReducedMotion.ts:1-19`

`matchMedia("(prefers-reduced-motion: reduce)")`, initial value + a `change` listener, so it
flips live. When it flips on, the marquee's effect sets `shift = 0` → static ellipsis.

### 1.3 CSS — `src/App.css`

| Lines | Rule | Meaning |
|---|---|---|
| `458-473` | `.lane-task { display:block; min-width:0; max-width:100%; overflow:hidden; font-size:11.5px; line-height:1.35; color:var(--tx-1) }` | task row box (sans, full text colour) |
| `474-484` | `.lane-task-track:not(.ticker)` block + overflow hidden; its `.lane-task-copy` `overflow:hidden; text-overflow:ellipsis` | static state = ellipsis (fits, reduced motion, or not yet measured) |
| `485-492` | `.lane-task-track.ticker { display:inline-flex; white-space:nowrap; will-change:transform }` | the moving track |
| `493-497` | `.lane-row:not(.disabled):hover .lane-task-track.ticker { animation: lane-task-marquee var(--lane-task-dur, 7s) linear infinite; }` | **hover gate**; comment: "Marquee only runs while the card is hovered — so the rail isn't a wall of motion. A brief settle (0–14%) lets you read the start, then it scrolls one seamless wrap." |
| `498-501` | `.lane-task-copy { flex:0 0 auto; white-space:nowrap }` | |
| `502-510` | `@keyframes lane-task-marquee { 0%, 14% { transform: translateX(0) } 100% { transform: translateX(calc(-1 * var(--lane-task-shift, 0px))) } }` | hold then linear scroll |
| `682-696` | `.lane-branch { … font-family: ui-monospace…; font-size:9.5px; letter-spacing:0.01em; line-height:1.3; color:var(--tx-3); opacity:0.9 }` + comment "a long branch scrolls on hover via the shared Marquee" | branch row box (mono, dim) |
| `185-195` | `.rail` comment: lane content is clipped downstream by `.lane-task/.lane-branch overflow` | why the rail doesn't widen |

There is **no** `@media (prefers-reduced-motion)` block around the marquee; reduced motion is
handled in JS (no `.ticker` class → no animation rule matches). The other motion
(`.lane-work-dot.live`, `App.css:625-629`) is gated in CSS instead.

### 1.4 Behaviour summary (derived)

| Aspect | Value |
|---|---|
| Who scrolls | task title row and `⎇ branch` row of a lane. Not the lane name, not project names, not chips. |
| Overflow test | `copy.scrollWidth > outer.clientWidth` (strict), re-run on outer resize, text change, reduced-motion change |
| Shift (travel per loop) | `text_w + 32` px |
| Duration | `max(4, shift / 40 / 0.86)` s, rounded to 0.1 s (`toFixed(1)`) |
| Hold at start | first 14% of the duration, at `translateX(0)` (≥ 0.56 s; e.g. shift 300 → dur 8.7 s → hold 1.22 s) |
| Speed | linear; scroll phase = 86% of dur → exactly 40 px/s when unclamped; slower when the 4 s floor wins (shift < 137.6 px) |
| Direction | leftwards (text moves left) |
| End | wraps, no bounce: at 100% the second copy sits exactly where the first started, so the jump back to 0% is invisible; the hold then repeats at that same pose |
| Loop count | `infinite` while hovered |
| Hover | the whole `.lane-row` (status block + card) must be hovered; `.disabled` rows (missing/not_dir/not_git) never scroll. Terminated rows are not `.disabled`, so they still scroll. |
| Hover enter | CSS animation (re)starts at 0% → hold first |
| Hover leave | animation rule stops matching → snaps back to `translateX(0)` instantly (no ease-out) |
| Not hovered | a ticker row shows the first copy clipped at the box edge, **with no ellipsis** (the ellipsis rule only applies to the `:not(.ticker)` state) and copy two clipped off-screen |
| Selection / focus | no effect. Selected lanes scroll on hover like others; lane rows aren't focusable, there is no focus-triggered marquee |
| Reduced motion | never `.ticker`; static single copy with an ellipsis |
| Two rows on one lane | both start together on hover (same hover gate), each with its own duration, so they drift out of phase |

## 2. React tests

None. `rg -i "marquee|lane-task|lane-branch|ticker|ResizeObserver|scrollWidth"` over
`src/**/*.test.{ts,tsx}` finds nothing, and there is no `Lane.test.tsx`. The lane-related
vitest files are about other logic:

- `src/lib/laneState.test.ts` (block state/animates), `src/lib/railGroups.test.ts`,
  `src/lib/railGroupView.test.ts`, `src/lib/drive.test.ts`,
  `src/components/board/LaneHeader.test.ts`, `src/components/board/useBoardLanes.test.ts`.

So the Rust tests must be written from the behaviour in §1.4. Natural pure cases (they match
the cut #100 T8, `plans/0100-gpui-rail-gaps/proposal.md:121-122,186`):

- `marquee_shift(text_w, box_w)`: fits → 0; equal → 0 (strict `>`); overflow → `text_w + 32`.
- `marquee_duration(shift)`: floor 4 s (e.g. shift 100 → 4.0); 300 → 8.7; 0.1 s rounding;
  scroll phase speed = 40 px/s when unclamped.
- offset at time t: 0 throughout the first 14%; linear to `-shift` at 100%; wraps at the period.
- gating: animates only if overflowing ∧ hovered ∧ lane available ∧ ¬reduced motion.

## 3. The GPUI side today

### 3.1 Where the rows are drawn — `gpui/app/src/group.rs`

- Module doc (`group.rs:1-24`): groups are cached views at a model height; pulses are SVG
  sprites animated in the scene "so a pulse never re-renders its group" (`:16-20`).
- Labels are built once per lane in `LaneLabels` (`:229-255`): `task_title:
  Option<SharedString>` (`:235`), `branch` = `format!("⎇ {b}")` (`:236`, `:274-276`), rebuilt
  only when `same_source` changes (`:260-265`).
- `lane_row` (`:1575-1604`): the row body `div().id(l.body).flex().gap(9).group(LANE_GROUP)`
  (`:1580-1587`), opacity 0.6 if not available, click/context menu only when available.
- `lane_card` (`:1607-1685`): card `flex_col flex_1 min_w_0 … px(11) py(lane_pad_y)`;
  hover lift via `card.group_hover(LANE_GROUP, …)` only when available (`:1629-1635`).
  - **Task title row** `:1657-1667`:
    `div().h(px(m.lane_task_row)).line_height(..).text_size(px(11.5)).text_color(tx1).truncate().child(title)`
  - **Branch row** `:1668-1680`:
    `div().h(px(m.lane_branch_row)).line_height(..).font_family(MONO_FONT).text_size(px(9.5)).text_color(tx3).opacity(0.9).truncate().child(branch)`
- **Lane name** in `lane_head` (`:1706-1715`): `flex_1 min_w_0 truncate text_size(13) SEMIBOLD`
  — matches React's ellipsis-only name.
- Other ellipses in the file: subtitle `text_ellipsis_start` `:1032-1040`; drive/stage chips
  `:1779-1781`, `:1839-1841`; build label `:1879`.

### 3.2 Width / overflow knowledge

- Nothing measures lane text today. Overflow is left to `.truncate()` (GPUI's
  `overflow_hidden + whitespace_nowrap + text_ellipsis`).
- Row heights are fixed in `gpui/model/src/layout.rs`: `RailMetrics` (`:14-57`) with
  `lane_task_row: 11.5 * 1.35` and `lane_branch_row: 9.5 * 1.3` (`:81-82`); `LaneRows`/
  `lane_rows` (`:91-112`) port Lane.tsx's row conditions (`task: lane.task.is_some()`,
  `branch: ok && branch.is_some()`). A marquee changes no height, so `lane_height`
  (`:114`) and the cached-view sizing are unaffected.
- The rail width is fixed: `RAIL_WIDTH = 304.0` (`gpui/app/src/cli.rs:36`; used by focus at
  `focus/mod.rs:1531`). The text box width is therefore static: 304 − rail padding 2×10
  (`rail.rs` `.p(px(10.))` ~`:1533`) − group border 2 − body `pl 17 + pr 4` (`group.rs:1411-1412`)
  − block 14 (`BLOCK_W`, `:71`) − gap 9 − card border 2 − card `px 11`×2 ≈ **214 px**
  (verify; a scrollbar or a resize of the rail would change it).
- The groups are drawn as cached views laid out at the model's height
  (`rail.rs:1461-1466`, `view.cached(StyleRefinement::default().w_full().flex_none().h(px(p.height)))`).
- **Text measurement pattern exists in the board**: `trait Measure { fn width(&self, text,
  size, mono) -> f32 }` and `WindowMeasure(&Window)` using
  `window.text_system().shape_line(..)`, ceil'd (`gpui/app/src/board/card.rs:300-328`), fed
  from `row.rs:209` / `board/mod.rs:1270`. Fonts: `UI_FONT = "Inter"`,
  `MONO_FONT = "JetBrains Mono"` (`gpui/app/src/assets.rs:12-14`). A custom element that
  shapes lines in `request_layout` also exists (`card.rs:990-1015`).
- Why #100 cut measurement (`plans/0100-gpui-rail-gaps/proposal.md:272-274`, V9):
  "Measuring text at prepaint would rerun on every cached-group miss, and every scroll frame,
  with nothing consuming it." Measuring once per label change (in `LaneLabels`) avoids that.

### 3.3 Pure rule modules in `gpui/model`

`gpui/model/src/` has `rail_drop.rs`, `rail_expanded.rs`, `rail_group_view.rs`,
`rail_groups.rs`, `rail_menus.rs`, `rail_order.rs`, `layout.rs`, `lane_state.rs` — **no
marquee module** and no `marquee` symbol anywhere under `gpui/` (case-insensitive grep: zero
hits). A new `gpui/model/src/rail_marquee.rs` (or a section of `layout.rs`) would be the
natural home for `marquee_shift` / `marquee_duration` / offset-at-t / gating.

### 3.4 Reduced motion

- `gpui/app/src/motion.rs:18-21,41-80`: `reduced_motion(flag, env, system)` — `--reduced-motion`
  wins, then `KEITORA_REDUCED_MOTION` (`1/true/yes/on`, `0/false/no/off`), then
  `SPI_GETCLIENTAREAANIMATION` on Windows; `None` elsewhere.
- Set once at startup into GPUI's `App::reduce_motion`: `gpui/app/src/main.rs:309-323`. A
  screenshot forces reduced motion unless `--pulse-pose` is given (`main.rs:310-313`). There
  is no live listener (React's hook flips live; GPUI reads it once).
- Read per render via `motion::pulse_clock(cx)` → `None` under reduced motion
  (`motion.rs:180-189`), stored as `Ctx.clock` (`group.rs:430-438`, set at `:576-583`). Other
  readers: `rail.rs:705` (reveal scroll jumps), `board/row.rs:207`.
- Tests flip it with `cx.set_reduce_motion(true)` (e.g. `board/tests.rs:539`,
  `motion.rs:384-393`).

### 3.5 Hover on a lane

- **Style-only today.** `LANE_GROUP = "rail-lane"` (`group.rs:142-143`); the row body sets
  `.group(LANE_GROUP)` (`:1584`) and the card uses `group_hover` for the lift (`:1629-1635`).
  No lane hover state exists in any view, so nothing can start an animation on hover yet.
- Stateful hover pattern to copy, from the board: an element `.on_hover(move |on, _, cx|
  hover(id, *on, cx))` (`board/card.rs:797`) feeding a `HoverHook` that updates the owning
  view and `notify`s only on change (`board/row.rs:140-176`), with the pure
  `hover_next(hovered, id, on)` (`board/row.rs:189-196`; same in `board/lane.rs:177-185`).
  A test of it: `board/interaction_tests.rs:407`
  (`hovering_notifies_only_the_rows_it_leaves_and_enters`); helper `hover()` at
  `board/tests.rs:659`. Rail tests dispatch raw `MouseMoveEvent`s via `Rig::mouse`
  (`gpui/app/src/rail_tests.rs:2128-2147`).
- Hovering would re-render that one group (`GroupView` is the unit); acceptable once per
  enter/leave if the motion itself runs in the scene.

### 3.6 #91's pulse pattern (the model to follow) — `gpui/app/src/motion.rs`

- `PulseSpec { period, from_alpha, to_alpha }` (`:117-131`), constants `WORK_DOT`,
  `BLOCK_SHAPE`, `BLOCK_GLOW` (`:133-153`), `PULSE_FPS = 15.0` (`:34-35`).
- `timed(spec)` → `TimedTransformation::new(period).from(alpha).to(alpha).alternate()
  .with_easing(EaseInOut).with_max_fps(PULSE_FPS)` (`:155-164`).
- `PulseClock { Scene, Held(f32) }` (`:166-172`); `HeldPulse` global for
  `--pulse-pose` screenshots (`:174-178`); `pulse_clock(cx)` (`:180-189`);
  `sprite_motion(spec, clock)` (`:191-197`); `block_pulses(lane, selected)` gate (`:199-210`);
  perf counter `Pulses`/`pulses(props)` (`:212-253`).
- Drawn in `group.rs` as SVG sprites: `sprite(..)` → `svg().path(..).absolute()…
  .with_timed_transformation(motion)` (`:1149-1166`), `PulseSprites` (`:1184-1206`),
  `work_dot` (`:1211-1251`), `wait_ring` (`:1256`), `status_block` (`:1435`). Under reduced
  motion the static quads draw instead.
- Tests in `motion.rs:255-430` (spec constants, the scene transform equals `timed`, GPUI's
  pose vs the CSS curve, held pose, clock follows reduced motion, gating).
- **The GPUI limit** (gpui-pre 0.3.14, `src/elements/svg.rs`):
  - `TimedTransformation` exists only on `svg()` (`with_timed_transformation`, `:83`); it
    can animate `translate` (`Transformation::translate`, `:272`; `with_translation_easing`,
    `:444`) as well as alpha/scale/rotation.
  - Its phase is `elapsed` since the app's **shared** `synced_animation_epoch`
    (`window.rs:3102`; `at()`, `svg.rs:~485`): no per-element start time, no hold/delay, and
    `Easing` is a fixed enum (`Linear, Quadratic, EaseInOut, EaseOutQuint, Heartbeat`,
    `:338-368`) — no custom curve for a 14% hold. Text (glyphs) can't take it at all.
  - `with_animation` / `Animation` (`src/elements/animation.rs:13-60`) takes any easing
    closure and works on any element, but drives by **re-rendering** (`max_fps` optional),
    which #91's rule forbids for idle pulses (`gpui/FRICTION.md:1140-1145`).
  - This is the gap #100 named: "`TimedTransformation` exists only on `svg()`, with no start
    time or hold" (`plans/0100-gpui-rail-gaps/proposal.md:118-125`).
- Vendored platform patches live in `gpui/vendor/gpui-pre-windows` (built by
  `perf/gpui-patches/apply.ps1`), per `gpui/FRICTION.md:1155-1163`; a glyph-translate patch
  would join that set.

### 3.7 Perf harness suites relevant to the rail — `gpui/perf/README.md`

Run with `pwsh scripts/gpui-perf.ps1 [--only 'a,b'] [--runs N]` (`:6-11`).

| Suite | Run | Gate (`README.md` line) |
|---|---|---|
| `rail-live-large` (+ `focus-live-large`, `grid-live-large`) | `--live-perf`, `large`, 12 groups open, ticks every 250 ms, 10 s | CPU, group renders/s, tick apply + draw p50, memory (`:33`) |
| `rail-idle-reduced` | `--live-perf`, no ticks, `--reduced-motion` | idle CPU (`:34`) |
| `rail-idle-pulsing` | `--live-perf`, no ticks, motion on, 12 groups open | group renders/s ≤ 1, presents/s ≥ 10; CPU reported (`:35`) |
| `rail-startup-normal`, `rail-startup-large` | `--startup-perf` | first frame, loaded, working set (`:31`) |
| `rail-drag` | `--drag-perf`, `large` | draw p50 (`:38`) |

Notes: no suite hovers, so a hover-gated marquee should leave every number unchanged — but
measuring text in render/labels would show in `rail-startup-*` and `rail-live-large` draw p50.
Pulse suites fail their reduced-motion check if Windows' "Show animations" is off and
`KEITORA_REDUCED_MOTION` is stripped (`:136-140`). The pacer still wakes at display rate
while any sprite animates (`gpui/FRICTION.md:1150-1153`).

### 3.8 Screenshots

- CLI (`gpui/app/src/cli.rs:1-13`): `--screenshot out.png [--pulse-pose peak|rest]
  [--width] [--height] [--reduced-motion] [--scenario normal|large|…] [--theme dark|light]
  [--expanded a,b] [--demo …] [--drag-demo]`. `PulsePose` → level 1.0/0.0 (`cli.rs:181-198`);
  parsed at `cli.rs:716-724`; `--pulse-pose` needs `--screenshot` without
  `--reduced-motion` (`cli.rs:911-912`, test `:1182-1195`).
- Needs a build with `--features screenshot` (`gpui/app/Cargo.toml:15`;
  `main.rs:193-195`). Implementation: `gpui/app/src/screenshot.rs:1-20` (offscreen window,
  `render_to_image`, frozen frame; drag/pane/board/`--demo` phases via `demo.rs`).
- Screens are kept in `gpui/results/screens/` (`plans/0084-gpui-rail/parity.md:3-4`).
  Text in screenshots uses ClearType subpixel AA (`gpui/FRICTION.md:38`).
- A held marquee pose (like `HeldPulse`) plus a hover demo would be needed to screenshot it
  deterministically; nothing hovers in screenshots today.
- Fixture titles are short (`gpui/backend/fixtures/normal.json:73-113`, e.g. "Speed up the
  asset cooker"; branches like `feature/inventory`, `:41-59`); `large` generates
  `Task {id} for {name}` / `feature/{name}-{i}` (`gpui/backend/src/scenario.rs:399-405`).
  At ~214 px none likely overflow, so a long-title fixture or demo is needed to see it.

## 4. Where the cut is recorded

- `plans/0084-gpui-rail.md:23` — R8 stretch: "Marquee on hover for long task titles and
  branches (fallback: ellipsis)"; `:88` risk ("may need custom elements"); `:179` R8 cut.
- `plans/0084-gpui-rail/loss-report.md:26` — "sticky header, marquee and animated open (R8)".
- `plans/0084-gpui-rail/parity.md:18` — `| Marquee for long titles | gap (cut) | long text
  ends with an ellipsis; animating text needs a GPUI glyph-animation patch |`.
- `plans/0100-gpui-rail-gaps/proposal.md`:
  - `:17-18` goal lists the marquee (model, measurement, static fallback; no animation);
  - `:118-125` D8 (`marquee_shift`, `marquee_duration`, measure at prepaint; animation needs
    "glyph sprites with a start time and a hold, in #91's patch set");
  - `:147` D10 out of scope; `:186` T8; `:198` commit 9;
  - `:272-274` **V9: "The marquee is cut from this task (replaces D8)"** — math and
    measurement moved to the follow-up with #91's glyph-animation patch; `:286` "The marquee
    commit goes."
- `plans/gpui-poc-completion.md:70` — the #100 row still lists "a marquee for long titles"
  (not updated after V9). There is **no #125 row** in that file yet.
- `gpui/FRICTION.md` has no marquee entry; its relevant notes are "Scene animations exist for
  SVGs only" (`:286-290`) and the scene-pulse section (`:1138-1153`).
- `plans/0078-cross-worktree-driving/05-ui.md:38` and archived 0056 plans mention the React
  `Marquee` component only as existing UI.
