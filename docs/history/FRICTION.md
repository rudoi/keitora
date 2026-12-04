# Friction log (GPUI rail)

> **Historical.** The friction log of the GPUI rail port, kept for reasons and measurements. It
> names paths and crates (gpui/…, keitora-ui-*) that were renamed in the architecture sweep; see
> docs/architecture.md for the current layout.

Continues `spikes/gpui-term/FRICTION.md`: what was confusing or missing, API mismatches with
`plans/0082-gpui-spike/reference.md`, build times, and the workarounds, appended as the rail port
goes.

## App shell: window, theme, store, static rail, screenshots

- **Build times (debug, `-j 4`, quiet machine, root target dir):**
  - First `cargo test -p keitora-gpui --no-run`, with every GPUI crate built with
    `test-support`: **about 101 s**.
  - The plain `cargo build -p keitora-gpui` afterwards: **about 45 s more**. Tests and the
    `screenshot` feature turn on `test-support`; a plain build doesn't. So the root target dir
    holds two builds of the GPUI stack, and switching between them costs a rebuild the first
    time.
  - Incremental after touching one view file: **about 5 s**, nearly all of it linking a 62 MB
    debug binary.
  - First `clippy --all-targets` over the model, backend and app: **about 55 s**.
  - The root `cargo test --workspace -j 4` with the app in the workspace: **about 2 min 15 s**
    once, then about 20 s warm.
- **`render_to_image` on Windows works, but not the documented way.**
  - `HeadlessAppContext` plus `gpui_platform::current_headless_renderer()` is how gpui-kit's own
    rendering tests do it. That route returns `Ok(None)` on Windows (only Metal and WGPU have a
    headless renderer), and the kit's `rendering` test prints "skipped" there.
  - The real `WindowsWindow` implements `render_to_image` under `test-support`: the DirectX
    renderer copies its render target into a staging texture. So screenshot mode opens a real
    window with `show: false` and reads it back. Nothing appears on screen.
- **A never-shown window renders 1×1.**
  - The DirectX renderer is created at 1×1 and resizes only on `WM_SIZE`. A window that is
    never shown never gets one, so the first PNG was 1×1 pixel.
  - The fix: an explicit `window.resize(size)`. That sends `SetWindowPos` from an executor
    task, which produces the `WM_SIZE`. Then wait about 200 ms on a timer and draw twice before
    `render_to_image`.
  - Found by reading `gpui-pre-windows/src/events.rs` (`handle_size_change`).
- **Scale factor.** The window's scale comes from the monitor DPI (`GetDpiForMonitor`), not from
  anything an app can set. This machine is at 96 DPI, so scale is 1.0. At any other scale the
  screenshot code resamples to logical pixels (Lanczos3) and says so on stderr.
- **Screenshot text uses ClearType subpixel AA**, so glyph edges have coloured fringes when you
  zoom in. A WebView2 screenshot of the React rail would look similar. Worth knowing before a
  pixel diff.
- **Layout snaps to whole pixels.**
  - The model's metrics follow the CSS line boxes, two of which are fractional: the task title
    is 11.5 × 1.35 = 15.525 px and the branch is 9.5 × 1.3 = 12.35 px.
  - GPUI rounded the rendered card to 469 px against a cached height of 468.45. The headless
    test caught the difference.
  - The app's `rail_metrics()` rounds those two rows. The store's `group_height` and the views
    both use it, so the cached height and the rendered card match exactly.
- **Missing CSS features, and what stands in for them:**

  | CSS | GPUI | Rail stand-in |
  |---|---|---|
  | `letter-spacing` | no style | dropped (`PROJECTS`, the stage chip) |
  | `text-transform` | no style | upper-cased in code |
  | `font-variant-numeric: tabular-nums` | no style (font features exist on `Font` but not as a style method) | not set |
  | `outline` | none | the focused dot's ring is an absolutely placed child |
  | `dotted` border | none | paused drive badges are dashed and faded |

  - **Fractional borders:** the style methods only exist for whole pixels (`border_1` …
    `border_8`; the `1p5` suffix exists for spacing, not borders). The 1.5 px borders (the
    brokered block, the focused-dot ring) set `style().border_widths` directly.
- **What maps cleanly:**
  - `box-shadow` with `inset` maps one to one (`BoxShadow { inset: true, .. }`). It covers the
    focused lane's 3 px bar, the needs-input edge and the tile ring.
  - `text_ellipsis_start()` covers the subtitle path's `direction: rtl` clipping.
  - `invisible()` keeps the work dot's slot.
- **Tailwind-name mismatches** cost two compile rounds:
  - `flex_shrink(f32)` takes the factor (there is no `flex_shrink()`).
  - `border_1p5` does not exist.
  - `AsyncApp::update_window` needs the `AppContext` trait in scope.
- **Icons:**
  - gpui-kit's default `Assets` has only about 100 icons, without `activity`, the help circle or
    `grip-vertical`.
  - The app uses `AllAssets` (the full Lucide catalog) behind its own `AssetSource`, which also
    serves the provider glyphs.
  - Lucide's `circle-help` is `circle-question-mark` in this catalog.
- **Fonts:**
  - `cx.text_system().add_fonts` with static Inter files (Regular, Medium, SemiBold and Bold,
    about 1.67 MB) and JetBrains Mono Regular (about 270 KB), both OFL 1.1. They resolve by
    family name (`"Inter"`, `"JetBrains Mono"`), and weight 650 snaps to the nearest file.
  - The variable `InterVariable.ttf` was skipped: named-instance selection through DirectWrite's
    in-memory collection was not worth the risk.
  - `⎇` isn't in either font and falls back to a system font, which works.
  - The headless test platform's `NoopTextSystem` accepts `add_fonts` without complaint.
- **Test support:**
  - `.test_support()` (gpui-base) changes the element type to `Observed<E>` when `test-support`
    is on, and is a no-op otherwise. Call it last in a builder chain.
  - `window.find(id)` returns the painted bounds, so a test can check the card's natural
    height against the model.
  - The test macro needs the `gpui-pre` dev-dependency renamed to `gpui`, plus gpui-kit with
    `test-support` as a dev-dependency for `gpui_kit::test`.
- **Notification counting:** `cx.observe(&entity, ..)` on each group entity gives a clean way to
  prove V1, that a store update re-renders only the changed group.
- **Executor-driven mock:**
  - A `Timer` adapter over `BackgroundExecutor::timer` lets the mock's ticker and the 2.5 s
    activity poll run on GPUI's executor.
  - Under `TestAppContext`, `advance_clock` drives both deterministically. No real sleeps.
- **serde_json `preserve_order` is new with GPUI, not inherited from Tauri.**
  - In the root workspace, Tauri enables it only on its *build-dependency* copy of serde_json.
    Resolver 2 keeps that separate.
  - `gpui-pre` and `gpui-pre-http-client` turn it on for normal dependencies, workspace-wide.
  - One `keitora-cli` test asserted serde_json's default sorted key order and failed under
    `cargo test --workspace`. It now sorts the keys before comparing. `cargo test -p keitora-cli`
    alone never shows this, because features unify only across the packages being built.
- **futures:** `UnboundedReceiver::try_next` is deprecated in 0.3.32 (use `try_recv`), and the
  workspace denies warnings.

## Interactions: collapse, menus, selection, hints, dock

- **Build times (debug, `-j 4`, warm):** an incremental `cargo test -p keitora-gpui` after an
  app change takes **about 7 s**, and the `screenshot` build about 10 s. The first compile of
  all the interaction code had one error (a missing test import) plus four dead-code
  warnings, which the workspace denies.
- **The context menu and cached views work together.** `ContextMenuExt` builds its
  `PopupMenu` in a `window.defer` and then calls `window.refresh()`, which bypasses view
  caches for a frame. So a right-click menu on a lane inside a cached `GroupView` opens
  without that view being notified. The menu keeps its open state in element state under
  the trigger's id. With no id it falls back to the code location, so every lane would
  share one state. The ids come from project and worktree keys (`ids.rs`).
- **`.test_support()` and `.context_menu()` don't compose.** `Observed<E>` implements
  neither `ParentElement` nor `Styled`, and `ContextMenu<E>` can't be observed either. Each
  trigger is therefore split into an observed outer wrapper (`group-head:*`, `lane:*`) and
  an inner trigger that carries the menu. Tests click the wrapper's centre, which lands on
  the trigger.
- **The ⋯ button can't reuse `ContextMenuExt`.** There's no way to open it from code, and
  `DropdownMenu` only works on gpui-component's `Button` (it needs `Selectable`). So the
  group view owns a `PopupMenu` and draws it as `deferred(anchored())` from a zero-size box
  at the button's bottom-left corner. It is dismissed through a `DismissEvent` subscription.
  - **Focus return (V11):** `PopupMenu::set_previous_focus` is `pub(crate)`. The public
    `action_context(handle)` also restores focus on dismiss, and since every entry uses
    `on_click` rather than an action, it changes nothing else.
  - A `track_focus` div takes focus on mouse down by itself, so the button is focused
    before the menu opens.
- **Menu labels aren't test-visible by default.** `PopupMenuItem::new(label)` renders the
  label as a plain child, which isn't recorded as test text. Every entry is a custom
  `PopupMenuItem::element` instead, with `.test_support()` (to click it by id) and
  `.test_text(label)` (for `gpui_base::test_support::texts`). This also gives the rail's
  type scale, the urgent colour and disabled-reason tooltips. Disabled items get no click
  handler, and the arrow keys skip them.
- **`KeyBinding::new("secondary-1", ..)` panics.** `secondary-` needs an OS or keyboard
  mapper (`KeyBinding::load`). A `chord!` macro picks `cmd-` or `ctrl-` at compile time
  instead. The window root binds no digit chords, so Ctrl+1..9 don't collide with it.
- **Modifier and key events follow focus.** With nothing focused, the dispatch path is only
  the window root, so `on_modifiers_changed` and the rail's key context never see anything.
  The rail takes focus when it is attached to its window. A key binding consumes its
  keystroke before `on_key_down`, so the Ctrl+N handler also feeds the hint reducer its
  "other key".
- **A never-shown window is inactive.** The activation observer, which hides the hint when
  the window loses focus, released the `--hints` state in screenshot mode. Offscreen runs
  skip `attach` (no focus, no observer).
- **A bold mono face falls back.** Only JetBrains Mono Regular is bundled, so bold digits
  rendered in a serif system face. The hint numbers use Inter Bold instead.
- **Hover:** `group(..)` plus `group_hover(.., |s| s.opacity(1.))` reveals the header's
  actions. There is no `pointer-events: none`: an invisible button still takes clicks. That
  is harmless here, because the pointer is on it, and so it shows. The lane buttons are
  always shown, which matches the React CSS (it has no hover rule for `.lane-actions`).
- **`position: absolute` with `inset: 0` sits inside the border**, as in CSS: on a dashed,
  brokered block the number is inset by 1.5 px.
- **The test API is good.** `gpui_kit::test::TestWindowExt` (`click`, `right_click`,
  `press`, `try_find`) moves the pointer and renders at every step, so hover, menus and
  focus behave as they do live. `advance_clock` drives the 300 ms hint delay, and the
  mock's manual `tick()` drives the cold switch and the restart phases. All 15 UI tests were
  stable over repeated runs.

## Drag reorder: header drag, drop line, optimistic order, auto-scroll

- **Headless drag worked first time; no store-level fallback was needed.** The V8 fallback
  rule (store-level tests over fake bounds) was not used for the UI tests. Dispatching
  `PlatformInput::MouseMove` / `MouseDown` / `MouseMove` (past the threshold) / `MouseUp`
  through `window.dispatch_event`, with a `render_frame` after each, drives GPUI's real
  `on_drag` / `on_drag_move` / `on_drop` path deterministically; all ten drag UI tests
  were stable over five full-suite runs. The store also has its own drag tests over
  recorded fake bounds, because they are cheap and pin the arithmetic.
  `gpui_kit::test::TestWindowExt::drag` exists too, but it moves and releases in one call,
  so there is no way to look at the mid-drag state; the tests use their own steps.
- **The drag threshold is 2px, not dnd-kit's 4px.** `DRAG_THRESHOLD` is a private
  constant in `gpui-pre`'s `div.rs`, so it can't be changed per element. A press that
  moves 2-4px now starts a reorder drag where React would still have toggled the group.
  A test pins that a 1.5px wobble stays a click.
- **The cursor offset is measured at activation, not at mouse-down.** GPUI computes
  `cursor_offset = position_at_threshold - hitbox.origin`, so the lifted copy starts
  exactly over the header and keeps the 2px+ nudge as its grab point. The overlay centre
  is therefore `pointer - offset + header_height / 2`, which is the same formula React
  uses.
- **There's no drag-cancel callback.** `on_drop` only runs when the release lands on an
  element that registered it, and GPUI clears `active_drag` on any other mouse-up
  without telling anyone. Handled two ways:
  - `on_drop` sits on the rail's root, so any release inside the window drops.
  - The rail's `render` checks for "our drag state, but `!cx.has_active_drag()`" and
    defers a cancel. That covers a release outside the window and a platform-ended drag.
    A test ends the drag with `cx.stop_active_drag` to exercise it.
  - Escape is handled in the rail's `on_key_down`: `cx.stop_active_drag(window)` and then
    the store cancel. The mouse-up that follows neither drops nor clicks, because GPUI
    cleared the header's pending mouse-down when the drag started.
- **The active drag view paints last, above everything.** That includes deferred draws,
  so no `deferred().with_priority()` can put the drop line above the lifted copy. The
  React line is above the copy (z-index 1000), and the copy often hovers right over the
  gap, so without a fix the line was hidden in the mid-drag screenshot. The fix is that
  `DragPreview` draws the line again, absolutely positioned from its own origin (the
  pointer minus the grab offset), reading the line's window position from the rail. A
  test asserts that both lines have identical bounds.
- **`on_drag_move` fires in the capture phase for every move while a drag of that type
  is active, wherever the pointer is.** It is not hit-tested, so one listener on the list
  container (V2) sees moves over the dock and the top row too. `DragMoveEvent::bounds`
  is the container's own hitbox, not the drag's.
- **Bounds at prepaint:** `on_children_prepainted` on the list container gives every
  card's bounds each frame. That includes cached `GroupView` children, which report
  their cached-style bounds. The header spans come from the model's `header_height`
  rather than measuring inside the cached views, because cached views don't prepaint
  their children when they're reused. Updating the rail entity from that callback (no
  notify) is fine during prepaint.
- **Auto-scroll:** `ScrollHandle::set_offset` plus a notify scrolls the list, and
  `max_offset()` (a `Point`, positive) bounds it. The layout recorded at the last
  prepaint is shifted by the scroll delta (`DropGeometry::scrolled`), so the slot
  follows the list moving under a still pointer without waiting for the next frame.
  The 16ms step loop is an executor timer, so `advance_clock` drives it in tests.
- **Latest-wins save loop:** the store's `LatestWins` plus one spawned task that loops
  while `finish()` hands back a waiting order. Spawning the follow-up save from inside
  the finishing task would replace (and drop) the `Task` that is still running, so the
  loop avoids that. A delayed mock (`GpuiTimer` over the test executor and
  `MockBackend::delay`) shows three rapid drops making two calls: the first, then the
  latest.
- **Toast gap:** a failed save rolls the order back and prints to stderr (the React rail
  toasts it). The last error is kept on the view for tests.
- **Not ported:** hover actions standing down on the other groups mid-drag (the CSS
  `.dragging` rule), the grabbing cursor on every header, and the dnd-kit
  announcements. Keyboard reorder remains cut (V10).
- **Scripted drags in a real window:** `window.dispatch_event` and `window.draw` are
  public without `test-support`, so `--drag-perf` and `--drag-demo` drive the same
  pointer path in the app. In the `large` scenario the first group is open with eight
  lanes, so the second header is below the fold at 900px. The run picks the first
  header that is on screen.
- **Frame times during a drag** (`--drag-perf --scenario large`, 12 groups, 240 Hz
  display, 4.17ms refresh interval, one synthetic move per frame, 300 frames):
  - Debug: the frame-to-frame delta had p50 15.9ms and p95 18.2ms. The synchronous
    `window.draw` cost was p50 15.7ms, p95 18.7ms and max 23.2ms.
  - Release (the first build took 3 min 5 s at `-j 4`), over two runs: the delta was
    p50 4.17ms, p95 4.75ms and max 5.5ms. That is locked to the 240 Hz refresh, and no
    frame went over 1.5× the interval. The draw cost was p50 1.15ms, p95 1.3ms and max
    2.1ms, about 28% of a 240 Hz frame.
  - Debug runs about 14× slower than release, and so it misses every 240 Hz frame.
    Judge drag smoothness on release builds only.

## Live updates, pulses and perf

- **The headless test platform draws after every effect flush.** `App::flush_effects` in
  test mode draws every dirty window as soon as the effect queue empties, so two updates
  in one virtual tick are two frames, where a real window would coalesce them at vsync.
  And `TestWindowExt::render_frame` calls `window.refresh()` first, which bypasses every
  view cache: a render-count test that uses it sees every group render every frame.
  The live-tick tests draw with `window.draw(cx)` instead.
- **A cached view re-renders when it moves.** `AnyView::cached` keys its cache on the
  view's bounds, origin included (plus content mask, text style and opacity). So when a
  group changes height, every group below it re-renders, and so does every visible group
  on each frame of a scroll. V1's "unchanged groups render 0 times" holds for groups that
  neither change nor move. Over 8 live ticks with every group open, `normal` had 11
  changes and 15 renders, 1 of them from a move; `large` (default expansion) had 80
  changes and 90 renders, and the 16 (tick, group) pairs that neither changed nor moved
  rendered 0 times.
- **Notifying a child view dirties its ancestors** (`mark_view_dirty` walks the view
  path), so every group render also re-renders the root `RailView` (top row, list shell,
  dock). Rail renders per second is therefore the frame rate.
- **One `Animation` per pulsing element drifts apart.** Each `AnimationElement` keeps its
  own `max_fps` timer and only re-arms it while its own "pending" flag is clear. If a frame
  lands between two elements' timers, they re-render the view separately from then on, so
  a view with N pulses can render up to N × 15 times a second. The headless test hit it at
  once (58 renders in 2 s for a group with a block and a work dot, against 30). The rail
  now wraps each group card in **one** driver (`Animation` with `max_fps(15)` and
  `repeat_synced()`, whose own value is unused), and every pulse in the group computes
  its level from one app-wide clock (`background_executor().now()` against an epoch
  global; virtual in tests). A group with pulses renders at most 15 times a second.
- **Drivers in different groups are not frame-aligned.** In `normal`, 2 pulsing groups
  gave 31 group renders/s but 18 frames/s; in `large` with 12 pulsing groups, 145 group
  renders/s came in 12 frames/s (they happened to align). A single app-wide pulse ticker
  that notifies all pulsing groups together would fix the frame count; not done.
- **The driver wraps the card even without pulses** (a 1 ms one-shot that finishes after
  its first frame), because an `AnimationElement` adds its id to its children's global
  ids: wrapping only while pulsing would reset the menus' and hovers' element state each
  time the pulses start or stop. Cost: one extra render per group when it is created.
- **Reduced motion:** `App::reduce_motion` / `set_reduce_motion` exist and
  `with_animation` honours them, but no platform sets the flag on Windows. The app sets it
  from `--reduced-motion`, `KEITORA_REDUCED_MOTION` or `SPI_GETCLIENTAREAANIMATION` (what
  Chromium maps `prefers-reduced-motion` to). A repeating animation under reduced motion
  renders at its start value, which is not the CSS reduced-motion look (the static glow
  ring), so the rail draws the static look itself and drops the driver. Screenshots force
  reduced motion, so they stay deterministic; they were unchanged pixel for pixel.
- **Scene animations exist for SVGs only.** `svg().with_timed_transformation(...)` animates
  a monochrome sprite's alpha, scale and rotation in the scene, without re-rendering any
  view. The rail's pulses use it: each pulsing element is a stack of sprites (the glow, a
  pre-blurred SVG, under the shape), so a box-shadow glow becomes a sprite of its own.
  A sprite is clipped and ordered by its laid-out box, so a glow's box is laid out at the
  padded size.
- **`BoxShadow::blur_radius` is the blur's σ, not CSS's blur radius** (the shader passes it
  as `sigma` to `prepare_blurred_rounded_rect`), so a GPUI shadow is about twice as wide as
  the same CSS shadow. The pulse glows follow CSS (σ = blur / 2), so their halos are tighter
  than the reduced-motion look's box shadows.
- **Process counters:** `windows-sys` (already in the lock file at 0.61) gives
  `GetProcessTimes` (CPU and creation time), `GetSystemTimePreciseAsFileTime` and
  `GetProcessMemoryInfo` with `PROCESS_MEMORY_COUNTERS_EX2`, whose
  `PrivateWorkingSetSize` is the private working set in-process, so the spike's
  `memsample` wasn't needed.
- **Release numbers** (`--live-perf` / `--startup-perf`, 240 Hz display; raw data in
  `gpui/results/perf-rail.json`):
  - First rail frame after process start: median 317 ms (`normal`) and 324 ms (`large`).
    Almost all of it comes before the mock's first read returns (the window, DirectX and
    the fonts); drawing the loaded rail is about 15-20 ms of it.
  - Private working set after load: 24.8 MiB (`normal`), 28.3 MiB (`large`), and
    35.5 MiB with all 96 `large` lanes open.
  - A tick's store update (`apply`: `build_groups`, the changed-group set and notifying)
    is p50 0.14 ms in `large`; the draw that follows is p50 0.4-1.1 ms, p95 1.7 ms with
    one group open and about 6 ms with all twelve open (a tick that changes a height
    re-renders every open group below it).
  - Pulses, `large` with all groups open and no ticks (74 pulses in 12 groups): 145 group
    renders/s and 11.3% of one core, against 0 renders and 2.0% with reduced motion. With
    ticks every 250 ms: 14.8% against 4.7%.
- **Build times:** the release build after these changes took 1 min 13 s at `-j 4`, and
  an incremental debug test build about 10 s.

## Review fixes and cleanup

- **Not done, by choice:**
  - CI's apt packages for the GPUI crates on Linux: this branch is never pushed, so CI
    never builds it.
  - Moving `gpui/` out of the root workspace: kept in it (the user's decision), so the
    root `cargo test --workspace -j 4` builds and tests the rail too.
- **Non-Windows builds:** no Linux or macOS target is installed here, so they were
  reasoned through rather than built. Every `cfg(windows)` item has a `cfg(not(windows))`
  twin, and the only helper reachable from Windows code alone (`proc_stats::from_ticks`)
  is now `cfg(any(windows, test))`, so `warnings = "deny"` holds elsewhere.
- **A hidden window draws no frames.** Waiting for `on_next_frame` after the
  screenshot's `window.resize` never returned (the 2 s guard fired every time): a window
  that is never shown gets no frame callbacks. The resize does reach GPUI, though, as a
  bounds change (`handle_size_change` → `Window::bounds_changed`), so the screenshot now
  waits on `observe_window_bounds` instead of a fixed 200 ms sleep, with a 2 s guard.
  A shot takes about 0.75 s instead of 0.93 s, and all twelve screenshots are pixel for
  pixel what they were.
- **`.test_support()` costs nothing in a plain build.** Without gpui-base's
  `test-support` feature it returns the element itself. The `screenshot` feature turns
  that feature on, so screenshot builds do wrap elements; perf builds don't.
- **Perf builds:** the render counters and the perf runs are behind a `perf` feature
  (`cargo build --release -p keitora-gpui --features perf`); a plain build rejects
  `--drag-perf`, `--live-perf` and `--startup-perf`.
- **`--drag-perf` now drops for real.** The old run stopped the drag before the
  mouse-up, so `on_drop` never ran. In `large`, the first group is open and fills the
  view, so no other header is on screen to drop onto; the run closes the other groups,
  then drags the second group to the top. Release build, 12 groups, 240 Hz, two runs:
  frame delta p50 4.16 ms, p95 4.64-4.73 ms; draw cost p50 1.15-1.17 ms, p95 1.29-1.34 ms
  (before: 1.19-1.21 and 1.33-1.35); a release in place 1.4-1.8 ms; the move to the top
  1.46-1.48 ms including its frame, with the order left to save.
- **Live numbers before and after** (release, `large`, back-to-back runs on the same
  machine; runs vary by about ±20 %):

  | Run | Before | After |
  |---|---|---|
  | All open, no ticks: CPU with pulses | 12.6-12.9 % | 12.6 % |
  | All open, no ticks: CPU, reduced motion | 2.5 % | 1.6 % |
  | All open: store update p50 / p95 | 0.15-0.19 / 0.21-0.32 ms | 0.18 / 0.34 ms |
  | All open: draw after a tick p50 / p95 | 1.14-1.33 / 6.8-9.1 ms | 0.93 / 6.3 ms |
  | Default, 250 ms ticks: CPU with pulses | 6.6-8.0 % | 7.0 % |
  | Default: store update p50 | 0.12-0.17 ms | 0.14 ms |
  | Default: draw after a tick p50 / p95 | 0.39-0.48 / 1.7-2.2 ms | 0.40 / 1.85 ms |

  The tick cost now runs with the background ticker stopped. A tick that changes data
  still rebuilds every group (`build_groups`), so its store update is about the same;
  the savings are in what a render no longer does (palette and `color-mix` shades,
  string and id formatting, per-lane health filtering) and in updates that change
  nothing, which now skip the rebuild entirely. The pulse cost is GPUI's re-render and
  paint of the pulsing groups, which this doesn't touch.

## Focus view: shell, terminal pane, overlays, zoom

- **Build times (debug, `-j 4`, quiet machine):** the first test build with
  `keitora-terminal` wired into the app took about 1 min; incremental test builds after
  an app change about 10 s; the `screenshot` build about 15 s on top.
- **`KeyBinding::new` wants a `&'static str`.** A `format!`ed chord is a temporary, so
  the shell's chords come from a `concat!` macro (Ctrl or Cmd picked at compile time).
- **An id-less element can't be observed.** `.test_support()` on a plain `div()` compiles
  but panics at paint ("test_support requires an existing ElementId"). Plain text that a
  test reads only needs `.test_text(..)`.
- **Two-frame sizing in GPUI.** The element measures in prepaint, hands the grid to the
  pane (`Entity::update` during prepaint is fine), and asks for another frame with
  `window.request_animation_frame()`, which notifies the current view, the cached pane,
  next frame. The `termFit` stabiliser commits on the second equal proposal.
  - Tests have no frame loop: `window.simulate_next_frame(cx)` delivers the callbacks.
  - The headless platform draws after every effect flush, so every flush also moves the
    fit along. A test that wants to see the attach spinner can't just advance the clock
    and look: the spinner's own notify redraws, the size commits and the pane opens in
    the same `run_until_parked`. The spinner test watches the pane's notifies instead.
  - `TestAppContext::executor().tick()` runs one task, which is how a test shows the
    attach snapshot is in the model before the pump has applied the first frame.
- **A hidden window gets no next-frame callbacks** (as with `on_next_frame` for the rail),
  so the screenshot capture redraws with `window.refresh()` a frame at a time until the
  focus view has been settled on two frames in a row, with a 16 ms executor timer between
  them, so queued pane events (the ended demo's exit) land first. The brand PNG
  (`img(Arc<Image>)`, decoded on the background executor) was ready by then every time.
- **Cached views work as hoped for the pane.** Toggling groups and mock ticks redraw the
  rail and the shell, and the cached pane (same bounds, not notified) renders 0 times;
  terminal output re-renders the pane only. One wrinkle: the first `draw` after a
  `render_frame` (which refreshes) re-renders cached views once, so render-count tests take
  their baseline after a plain frame.
- **Wide glyphs:** a CJK glyph's spacer cell is shaped as a space with the line forced to
  the cell width, so the glyph overhangs it and stays on the grid; row text reads
  `日 本 語` (`✓` is narrow). JetBrains Mono has no CJK; DirectWrite falls back cleanly.
- **Bold:** only JetBrains Mono Regular is bundled, so bold SGR text is synthesised by the
  text system. It reads fine at 13 px (the `Compiling`/`Finished` lines).
- **Cursor:** the focused cursor is a filled block with the glyph under it shaped again in
  the theme's `cursor_accent` (one extra shape per frame); unfocused it is an outline
  (`gpui::outline`), as xterm draws it.
- **Theme palettes reach the model:** the alacritty model resolved colours through one
  fixed palette; it now takes a `Palette` (`snapshot_with`) built from the terminal theme,
  so the 10 palettes recolour defaults and the 16 ANSI colours, and truecolor and the
  256-colour cube stay as sent.
- **Not done here:** live theme switching (no menu, G15), the overlay's Resume/recovery
  paths (recovery isn't ported, so `paneStatus` always gets an idle recovery), and the
  "↩ reattached" pill exists only under the mock (G16). Rail clicks in tests go to the
  observed `lane:*` wrapper; the inner `lane-row:*` trigger isn't registered.

## Focus view: input, clipboard, paste, drops, scrolling, live runs

- **Build times (`-j 4`, quiet machine):** incremental `cargo test -p keitora-gpui` about
  5 s to check, 30–40 s to link and run; the release build with `--features perf` took
  1 min 46 s from a debug-warm target, about 15 s after an app-only change.
- **Most of it worked first time headlessly.** 11 new GPUI tests on the mock; 10 passed on
  the first run. The one failure was a missing `.test_support()` on the banner's close
  button, so the test window couldn't find it to click.
- **Root bindings again.** As in the spike, `gpui_base::Root` binds `tab`, `shift-tab`
  and `ctrl-c` in its own context, so the pane binds them again in `"Terminal"` (deeper
  wins). Ctrl+V and Ctrl+Shift+V are bound too, so `terminalClipboard`'s pure decision
  (`clipboard_action_for_key` → `ctrl_c_outcome`) sees every chord before the encoder.
  `has_selection()` is a stub returning false until selection lands, so Ctrl+C is SIGINT.
  App chords (Ctrl+1..9, zoom) are the shell's bindings and never reach `on_key_down`.
- **Text only through the input handler.** `TestWindowExt::input` dispatches keystrokes
  with `key_char`, which GPUI routes to `replace_text_in_range` when no binding or
  key-down handler takes them: the same path as `WM_CHAR`, so the test sees one `Input`
  per key and no `Bytes`, which proves there's no double input.
- **Clipboard images:** `ClipboardItem` carries `ClipboardEntry::Image { format, bytes }`
  and `ExternalPaths`, and the test platform's clipboard round-trips both, so image paste
  is tested end to end (saved under an injected clip dir, the quoted path pasted).
  `ClipboardItem::text()` falls back to file paths, but it joins them with no separator
  and no quoting, so the pane reads the entries itself: text wins, then an image, then
  copied files, which paste as `terminalFileDrop`-quoted paths.
- **File drops:** a test dispatches `FileDropEvent::Entered` then `Submit`; GPUI turns
  them into a drag of `ExternalPaths` and a mouse-up, which `on_drop::<ExternalPaths>`
  receives through the cached pane. `drag_over` styles on a cached view would go stale,
  but GPUI refreshes the whole window on every mouse move during a drag, so the outline
  works. It sits on an absolute overlay, so the border never resizes the grid.
- **Wheel:** GPUI reports a scroll up as a positive `y` (the DOM's `deltaY` is the
  opposite), lines or pixels; there's no page mode, so `termFit`'s page branch is only
  reachable from the pure helper. A batch goes out from `window.on_next_frame`, so a test
  sees nothing until it delivers a frame, which is the per-frame batching it checks.
  Ctrl+wheel is ignored (React leaves it to the webview's zoom; zoom stays on keys).
- **The live-tail pill runs on the executor's clock** (`background_executor().now()`), so
  `advance_clock(150 ms)` drives the debounce in tests; the query is `scroll_offset` on
  the pane handle. (Since replaced: the pane keeps its own history, the pill is
  `TermModel::scrolled_back()`, and nothing is queried.)
- **Bug found by the live work:** `Terminals::Live` kept a second strong `Arc` to the
  Scratch source, so `FocusShell::shutdown` never dropped it and the panes stayed open
  until the process ended. The shell now moves the `Arc` out and holds the only one; a
  test checks the weak reference dies on shutdown.
- **Live smoke (`--smoke --terminals scratch`, release):** two lanes created, typed into,
  pasted into, 80 rows printed, paged up (the pill showed), jumped back to live, closed.
  The ledger shows 2 created, 2 closed. 0 panes are left under the scratch root, and all
  35 panes outside it are unchanged: the same ids before and after, none missing, none
  new.
- **Latency run, first attempt:** the gate between repeats (`\x03` sent as text, then
  `cls`, then wait for a bare prompt on row 0) never passed in a live cmd pane, so all 3
  repeats were flagged and no keys were typed. One pane was created and closed, and
  nothing was left behind. The gate now copies the spike's: Ctrl+C through the key path,
  300 ms, then `cls & echo RDY_^n`, and it waits for the marker row and the prompt. On
  failure, the screen's last rows go into the notes. The mock learned `a & b` and cmd's
  caret escape, so the gate dry-runs there first.
- **Latency run (500 keys × 3, hires injector, live stock herdr 0.9.5, rail live):** 1500
  of 1500 keys echoed, 0 dropped, none flagged. Pooled `t0_to_painted` was p50 42.3 ms
  and p95 53.7 ms, against the spike's 40.7 / 52.8. The gap is in herdr's round trip:
  `stdin_to_first_frame` was 34.5 against 33.1. The client side matched: frame read to
  painted was 7.4 ms in both. The grid was 120×43 here and 106×37 in the spike. An idle
  UnrealEditor was running throughout. Results: `gpui/results/perf-focus-typing-stock.json`
  (scrubbed).
- **Review pass on the focus view.** Fixed: a resize committed while a pane opened was
  lost (now sent once the open lands); a daemon that came back marked a pane running
  before its shell was ready; a cancelled Scratch create still held a slot (rapid lane
  switching hit `AtCapacity`, `AlreadyOpen`, or evicted a held pane); a paste that failed
  to write was silent; evicted panes' subscriptions piled up; a timed-out project switch
  in the load-pane setup could land late; the patched-binary check compared paths only
  as spelled. The spike (`spikes/gpui-term`) was left as it is: it stays the frozen
  baseline harness the focus view's numbers are compared against.
- **Paint path after the review (500 keys × 3, hires injector, private patched herdr,
  rail live, 120×43, an idle UnrealEditor running):** snapshot rows rebuilt only where
  alacritty reports damage, each row hashed once (FNV-1a) when built, one frame key per
  frame, a row's text built only on a cache miss, and the cursor glyph cached. Pooled
  `t0_to_painted` went from p50 8.2 / p95 10.4 ms to 7.5 / 9.4; frame read to painted
  from 7.2 / 9.4 to 6.5 / 8.4. herdr's side did not move (`stdin_to_first_frame` 0.82 →
  0.85). 1500 of 1500 keys echoed, none flagged; the teardown was clean and the live
  server's 35 panes were unchanged. Results:
  `gpui/results/perf-focus-typing-patched-after.json` (scrubbed).
- **Live-server panes are gone (after the byte stream landed).** A stock herdr drops the
  stream hello without a reply, so `--terminals scratch` on the live server ended every
  pane `Incompatible`, and the harness's `--live scratch` suite could no longer run. Both
  are removed, and asking for them names the replacement. The live smoke is now
  `--smoke --terminals isolated-patched`. The stock typing number comes from the spike's
  frames client on an isolated copy of stock `herdr.exe`, because the app can't render a
  stock server's panes. Every client that still talks to the live server (the smoke's
  `pane list`, the isolated session's before/after list, the guards' status) runs over a
  runner that allows only `status server --json` and `pane list`.
  That also means no run sweeps a Scratch pane an older, crashed live run left on the
  live server: its ledger is `ledger.jsonl` under the old scratch root, and any pane whose
  cwd lies under that root is a leftover to close by hand in herdr.
- **A temp `KEITORA_HOME` blinds the isolated guards.** They find the live server's markers
  through `KEITORA_HOME`. With a temp one they see no live server and refuse to start: a
  safe failure, but no isolated run can start. Live runs keep the real `KEITORA_HOME`
  read-only, and `scripts/gpui-live-snapshot.ps1` checks that no file under it changed.
  Tests keep a temp one.

## Focus view: selection and copy

- **Mouse events on a cached pane.** The terminal element inserts a hitbox in prepaint
  and registers window-wide `on_mouse_event` listeners in paint (down only when its
  hitbox is hovered; move and up always), as Zed's terminal does, so a drag keeps going
  outside the pane. A cached view that isn't re-rendered replays its last paint's
  listeners and hitbox, so the closures only hold the pane entity and read its state at
  event time.
- **Overlays occlude.** The "↓ live" pill got `.occlude()`, or a click on it would also
  start a selection on the grid under it. The banner already occluded, which a test
  tripped over: a refused link's banner sat over row 1, so a click there never reached
  the grid.
- **Headless mouse tests work as-is.** `dispatch_event` with hand-built
  `MouseDownEvent`/`MouseMoveEvent`/`MouseUpEvent` (setting `click_count` for double and
  triple clicks, `modifiers.alt` for a rectangle) hit-tests against the last rendered
  frame; a `render_frame` before each dispatch is enough. `right_click` on the pane's id
  opens the gpui-component context menu, and its items click by `menu::item_id`.
- **One model feed.** Every byte reaches `TermModel` through the pane's byte stream
  (`ByteStream::pump`, the model is its `Screen`); each pump that changed it bumps the
  version and runs the selection's accounting. The Scratch ready gate runs on that same
  model, in the pane (`ready_gate`); no second model watches for the marker.
- **Own scrolls.** Every scroll the pane sends (wheel batch, page keys, the live jump)
  is noted with the screen as it was; its repaint is lined up with `align_shift`, and
  the pending count expires after 1 s, since herdr may send no repaint for a scroll
  that moves nothing. Any other Frame clears the selection.
- **Cut: drag auto-scroll.** A drag past the top or bottom edge clamps to the viewport
  and sends no scroll; the selection stays bounded to what is on screen (React's xterm
  auto-scrolls). Recorded as a parity gap.

## Focus view: links

- **Hover and activation.** The link under the pointer comes from `links_at_row` on the
  logical line its row belongs to (rejoined through `RowReader`), or from an OSC 8
  hyperlink on the cell: alacritty 0.26 keeps `Cell::hyperlink()`, so OSC 8 is in, with
  the URI as the tooltip. Whether herdr's re-rendered Frames ever carry OSC 8 is
  unchecked (no live run here). The underline is a 1 px quad per row, the cursor a
  pointing hand set on the element's hitbox, and the tooltip a bottom-left strip.
  A click opens only when the pane is shown, the button is left, the press moved no
  more than 4 px and nothing is selected after the release.
- **Openers.** `Options::opener_context` feeds `opener_for` once at start-up; tests and
  every scripted, measured or offscreen run get the recording opener, and the test
  build itself counts as a flag. A real run only collects requests (URL, or the
  validated canonical file) and hands them to `App::open_url` / `open_with_system`
  afterwards; nothing in a test reaches either.
- **File links.** Relative links resolve against the cwd the Scratch pane was created
  in (`PaneHandle::cwd`), not the shell's current directory after a `cd`: herdr
  reports no live cwd here. The mock has no cwd, so file links are refused there with
  a banner before any opener sees them.

## Focus view: search

- **The field.** gpui-component's `InputState` (`gpui_kit::component::input`) is created
  on first Ctrl+F (it needs a `Window`), subscribed with `subscribe_in` for `Change` and
  `PressEnter { shift }`. The Input binds Up, Down and Escape (and Ctrl+C) in its own
  `"Input"` context, so the bar binds them again in `"TerminalSearch > Input"`; same
  depth, registered later, so ours win. Ctrl+C there copies the highlighted hit unless
  text is selected in the field, else `cx.propagate()` hands it to the Input's Copy.
- **Keys typed into the field still bubble to the pane's `on_key_down`**, which would
  encode named keys for the shell. The pane's key-down now returns unless its own focus
  handle is the focused one. The bar `.occlude()`s, so a click on it never starts a
  selection or refocuses the grid.
- **Settle on the executor clock.** The first cut slept once until the 500 ms cap and
  missed the repaint that arrived meanwhile (React re-arms its timer on the first write).
  The wait now looks again every 10 ms; a test drives it with `advance_clock`. Headless
  tests needed nothing else: `w.input` types into the focused Input, and `press("enter")`
  reaches it as `PressEnter`.
- **Highlight = selection.** `SelectionModel::select_cells` makes the hit a character
  selection; the bar keeps its points and only ever clears its own. A press while it
  shows opens no link. `set_value` emits no `Change`, so the screenshot demo sets the
  query on the pane directly.
- **Mock:** the existing `history_text` (rows, screen padded) and `set_app_mode` were
  enough; a full repaint restates the modes, so an app-mode test pushes output after
  switching to get content onto the alternate screen.

## Focus view: selection, search and links live

- **The smoke grew a selection/search/link pass** (`drive/select_search.rs`), run on the
  first lane of `--smoke`. Run three times in release on `--terminals isolated-patched`
  (private patched herdr 0.9.5, cmd, 120×43, an idle UnrealEditor running, no compiler):
  every teardown was clean (0 private panes left, the Job empty), and the live server's
  35 panes, identity and shared state were unchanged each time. Nothing was clicked;
  the system clipboard was never written (the copy text is checked through the same
  function Ctrl+C uses).
- **A drag needs a quiet pane.** The first run started dragging as soon as the last
  `sel` row showed; the prompt's Frame landed mid-drag, and as designed (any Frame that
  isn't our own scroll's repaint clears the selection) the selection went and 34 of 60
  moves painted nothing. The pass now waits for 400 ms without a Frame first. Idle
  herdr sends no Frames, so this is only about trailing output.
- **`read_history` format (observed):** LF line ends, a final newline, rows right-trimmed
  (not padded to the width). With a full screen its last 43 lines equal the screen.
  **The live screen is not padded:** after `cls` and 21 rows of output, it returned 22
  lines while the screen had 21 blank rows under the prompt. The search pads a short
  read back to the screen height (`pad_to_screen`) so rows line up with herdr's offset,
  which counts from the bottom of the full screen; the mock can now read unpadded too
  (`set_history_unpadded`) and a test covers two on-screen hits a row apart. `cls`
  also drops herdr's history. (Since replaced: search reads the pane's own rows, so
  `read_history`, `pad_to_screen` and `set_history_unpadded` are gone.)
- **Modes and OSC 8 do not reach the model.** A PowerShell one-liner writing
  `ESC[?1049h`, `ESC[?1000h` or an OSC 8 hyperlink to the console under herdr's ConPTY:
  the text showed, but `alt_screen()`, `app_owns_scroll()` and the cell's hyperlink
  stayed off/empty. Whether ConPTY or herdr drops them isn't separated here. So on this
  path `app_owns_scroll` never turns on live and the search would scroll under a
  full-screen app (herdr then sends the app arrow keys); OSC 8 links never hover.
  Both recorded as gaps.
- **Perf (release):** drag-select move to paint p50 8.2 / p95 9.4 / max 10.2 ms (60
  moves, one paint each, frames ~8.3 ms apart). A search step to the selected hit took
  127–137 ms (herdr's repaint plus the 40 ms settle), its first paint 8 ms after the
  key; the first search, with the 150 ms debounce, 362 ms. Results:
  `gpui/results/perf-focus-search-select.json` (scrubbed).

## Focus view: local history (archive, absolute selection, search)

- **The archive lives in the model.** `ByteStream::pump` takes one `&mut dyn Screen`, so
  the chunks (`Screen::history`) land on `TermModel`, and the snapshot builder reads
  archive rows for a view above the Term's history. The model's own `RowReader` is the
  pane's row reader (archive, history, screen); no separate wrapper type was needed.
- **alacritty keeps no count of rows dropped at the scrollback cap.** Absolute rows are
  counted from the top, so once the model's 10 000-line history is full, each new line
  moves every absolute row up by one. The model gives the Term 1 000 rows of slack past the
  cap and trims back after each feed, so it counts the rows that went and reports
  `RowShift::Up` (dropping the archive, whose seam no longer holds); a single feed that
  scrolls more than the slack past the cap renumbers the rows instead.
- **A chunk's last row loses its soft wrap.** alacritty marks `WRAPLINE` only when the
  next character is printed, and a chunk ends at its last row, so a logical line split at
  a chunk boundary (or at the archive/model seam) is not rejoined unless the server's ANSI
  carries the continuation.
- **A resize empties the archive until the next Snapshot.** The server renumbers history
  on a resize (a new epoch) and the stream drops its fill; nothing tells the client which
  absolute row its reflowed history now starts at, so the stream asks for a Snapshot once
  the size settles, and the model's reset numbers the archive again.
- **`ESC[3J` is seen as the Term's history shrinking** on the primary screen (alacritty
  has no event for it); the archive goes with it. Switching screens renumbers the rows
  (the alternate screen has no history, and the archive is hidden there), so it clears
  the selection.
- **vte's `Processor` allocates its 2 MiB synchronized-update buffer when built.** A state
  record or a mode event now goes straight to the Term's `Handler` (`set_private_mode`,
  `set_cursor_style`, `goto`); vte's own number-to-mode table is private, so the model
  keeps the list of `NamedPrivateMode`s and matches on their discriminants. Each archive
  chunk is still parsed by a scratch `Term` with its own `Processor` (a few per attach).
- **`RowReader::cells` builds a `String` per cell.** Search reads every row (up to about
  20 000), so the model reads row text straight from the grid (`row_text_cells`), tested
  equal to `buffer_row_cells` through the reader.
- **Memory** (`terminal/tests/scrollback_memory.rs`): a full archive (window 500 + 10 000
  rows) costs 29.3 MiB at 120 columns and 48.6 MiB at 200, on top of the model's history
  (30.2 / 48.8 MiB full). Both caps were kept for review.

## Board: layout and cards

- **Nested cached views don't stay cached.** On a cache miss GPUI renders the cached
  view with `window.refreshing` set (`view.rs`), so every cached view inside it renders
  again too. A row's notify dirties its ancestors, so with the board drawn cached in the
  shell (E3's "cached sibling of the stage"), any one row's change re-rendered every row:
  a probe notified the board and all four rows rendered. The same holds for the rail in
  the focus shell: a rail notify re-renders every group (in the rail-only window the
  rail is the root, so its tests never saw it). The board is therefore drawn **uncached**
  in the shell; its side lanes and rows are the cached views. A task change that touches
  one row now renders that row and the board's thin root (header and wrappers), and the
  other rows and the Open lane 0 times (tested with `window.draw`). Not changed for the
  rail: worth a look in the board's perf pass.
- **A cached view needs a definite size.** The side lanes are `w-fit` between 224 and
  272 px in React. To cache them, the board works out each lane's width from its cards'
  text (`card_width`, `side_lane_width`: the widest of the id and badges, the title up to
  its 200 px cap, the one-line tag row and the button) with `WindowTextSystem::shape_line`,
  once per lane change. The test text system measures 0, so headless lanes sit at 224.
- **The rows' idle drivers run on the virtual clock.** A row's 1 ms one-shot driver
  (kept so the card ids don't change when a pulse starts) is not done until the test
  clock moves; render-count tests advance it 100 ms before taking a baseline.
- **A button in a column stretches.** A `div` button under a block-like `div` fills the
  card's width (CSS's inline-block doesn't exist); the Claim and Release rows are `flex`
  rows so the buttons are content-sized.
- **Hover reveal:** Release on a reserved card uses `.group(..)` on the card and
  `group_hover(.., opacity 1)` on the button row, as the rail's header actions do; the
  invisible button still takes a click, which tests rely on.
- **Small stand-ins:** the "show done" checkbox is drawn by hand (a 14 px box and the
  Lucide `check`); the notice line ("Queued #id — @wt busy") clears after 4 s like a
  toast; the fly-in fade is linear over 0.22 s (framer-motion eases it).
- **Headless tests:** 15 board UI tests plus the store, card, lane and row units; all
  stable over five runs. Clicking a card's button through `TestWindowExt::click` reaches
  the button and not the card (`stop_propagation` in `on_click`, and on mouse-down for
  the drag still to come).
- **Build times (debug, `-j 4`):** an incremental `cargo test -p keitora-gpui` after a
  board change took about 25 s; the `screenshot` build about 15 s on top.

## Board: drag, the dispatch menu and the tag filter

- **GPUI repaints the whole window on every pointer move of a drag.** `Window::dispatch_event`
  calls `window.refresh()` after each mouse move while a drag is active, so every cached
  row and lane re-renders on every move, whatever the board notifies. E4's rule still
  holds for what the board itself does: starting or ending a drag notifies every row
  once, and a hover change notifies only the row it left and the one it entered
  (checked with `cx.observe` on each row over real pointer moves). The render-count side
  is tested by driving a hover change without a pointer event and drawing with
  `window.draw`; only the two rows re-render. What a drag frame costs with every row
  repainting is for the perf pass.
- **No element transform.** GPUI can rotate and scale only images and SVGs, so the lifted
  copy's 1.5° tilt is left out, and its 1.02 scale is applied to its sizes (padding, type,
  radius) instead. The copy keeps the shadow and the accent ring.
- **The drag constructor doesn't know the source's size.** `on_drag`'s constructor gets
  the grab offset only, so the copy can't take the card's width as dnd-kit's
  `DragOverlay` does. It takes its content's width within a compact card's range
  (188–260 px).
- **The target is the lane under the pointer.** dnd-kit's default collision is the
  droppable that overlaps the lifted copy most; GPUI's own drop targets are
  pointer-hit, and so is the board's (`board/drop.rs`, from bounds recorded at
  prepaint). The Open lane's whole column is a target, header included; in React only
  its body is. Both differ only along a lane's edge.
- **`on_children_prepainted` exists on `Div` only, not `Stateful<Div>`.** The rows area
  is a scroll container (stateful, for `track_scroll`), so the rows sit in an inner list
  div that records their bounds. The side lanes and the rows area come from one more on
  the board's body.
- **The dispatch menu is owned by the board and drawn by its card.** The card's caret
  draws the `PopupMenu` as `deferred(anchored().anchor(TopRight))` under itself, as the
  rail's ⋯ menu is. The menu reaches the card through an `Rc<RefCell<..>>` slot in the
  card hooks, not by reading the board entity: a cached row that read the board during
  its render would carry it among its accessed entities. Opening or closing changes only
  that card's row's props.
- **`d` is now a binding in `Board && !Input`.** A binding in plain `"Board"` would fire
  while the tag filter's field has focus (the field is a descendant), before the keystroke
  reached the field as text, which is why `d` started as a key-down handler. A `Not`
  predicate is evaluated against the whole context stack, so `!Input` is false whenever an
  `Input` is anywhere on the focused path: the field types its `d`. The binding also fires
  with the open menu focused, which closes it (React toggles); the board then takes the
  keyboard back itself, since dropping a `PopupMenu` without dismissing it restores nothing.
- **The tag filter is gpui-component's `Popover`**, as E5 says: a `PopupMenu` closes on
  any click.
  - Its trigger must implement `Selectable` (gpui-component's `Button` does), so the
    Funnel button is a small `RenderOnce` that does.
  - It is controlled (`.open(..)` plus `on_open_change`), so the lane knows when it is
    open, can close it from Escape and Clear filter, and resets the search on close.
  - `track_focus(field)` puts the keyboard in the search field on open, but only for a
    handle that exists when the popover renders: the field (`InputState`, which needs
    a `Window`) is made in the lane's render once the lane has tags, not on open.
  - The field binds Escape in `"Input"`, so the filter binds it again in
    `"BoardTagFilter > Input"`, as the terminal search does.
  - The search was kept; it cost nothing worth cutting.
- **gpui-component's `Checkbox` is `RenderOnce`, so it can't take `.test_support()`.**
  Each row is a wrapper div with the tag's id and its state as test text, holding a
  full-width checkbox that a click on the wrapper's centre reaches. The box is drawn in
  gpui-component's theme (a filled box with a dark check), not React's outlined box
  with an accent check.
- **Lucide's `filter` icon is `funnel` in this catalog.**
- **A hover-revealed button needs its opacity on a wrapper.** `TestWindowExt::click`
  refuses an element that isn't visible, and an element at opacity 0 isn't. The caret
  is hover-revealed like Release, so its opacity goes on a wrapper around the observed
  button (an invisible button still takes the click).
- **Not ported:** React's keyboard drag sensor (the dispatch menu covers keyboard
  dispatch); `dnd-kit`'s announcements.
- **Headless tests:** 22 new board UI tests (drag to an idle row, a busy row and Open;
  six refused drops; chips; hover notifications and renders; Escape, a drop outside
  and a platform-ended drag; the in-flight dedupe; a failed drop; auto-scroll; the
  menu's contents, order, actions and `d`; the filter's search, select, count, prune,
  clear and staying open), plus store, hit-test, lane and card units. The full app
  suite was stable over three runs.
- **Build times (debug, `-j 4`):** an incremental `cargo test -p keitora-gpui` after a
  board change took about 30–40 s, the `screenshot` build 10–17 s on top.

## Board: perf, and the rail's caches in the shell

- **The rail is now drawn uncached in the shell, as the board is.** Drawn cached inside
  the shell, any group's notify dirtied the rail above it, the rail missed its cache,
  and GPUI rendered it with `refreshing` set, so every group re-rendered with it: every
  pulse frame and every live tick re-rendered all the groups. Uncached, a pulse renders
  its group and the rail's thin root, and the other groups are reused. Headless
  `window.draw` tests in the shell (focus and board view) check that a 2 s pulse window
  renders only the pulsing groups (before the fix every group rendered 60 times), that
  a live tick renders only the groups it changed or moved, and that terminal output
  renders no group. The trade: a terminal frame now re-renders the rail's root (the
  top row, the list's wrappers and the dock), not just the shell's.
- **Before and after (release, `--live-perf --view focus`, `gpui/results/perf-shell-rail.json`):**
  draw after a live tick (large, all 12 groups open) p50 12.0 → 2.2 ms, groups rendered
  per tick 12 → 4.9; with ticks every 250 ms, CPU 29.4 % → 16.4 % of a core. Pulses
  alone barely move in `large`, because all 12 groups pulse there; in `normal` (2 of 4
  pulsing) group renders went 52 → 26 a second.
- **A focus change refreshes the whole window.** `Window::focus` calls `refresh()`, so
  opening the dispatch menu (the menu takes the keyboard) or the tag filter (its field
  does) redraws every view: about 28 ms on the `large` board, against 7–8 ms to close
  the menu or type a key into the filter (the Open lane re-renders).
- **A whole-window redraw of the `large` board costs about 25 ms** (release; 180
  cards, the rail and the shell), and a drag pays it on every pointer move, since GPUI
  refreshes the window on each one: frames came about 28 ms apart (about 36 fps on a
  240 Hz display), with all 12 rows and the Open lane re-rendering each move. The same
  sweep with only the board's own notifications (the board retargeted directly, no
  pointer event) draws in 1.7 ms and re-renders 0.1 rows a move. The pointer-move
  refresh is in GPUI; cheaper cards would cut the rest. Not fixed here.
- **A `TasksChanged` update re-renders the changed row and the Open lane**, and no
  other row: 120 updates (a card released to Open, then dispatched back) re-rendered 1
  row each and 0 rows that neither changed nor moved. Store 0.4 ms, draw 8.7 ms p50,
  most of it the Open lane's 60 cards (5.9 ms for that lane alone).
- **The perf run drives the board from one async task.** Effects (subscriptions such as
  the filter field's `Change`) flush when an `update_window` returns, not inside it, so
  each typed key is dispatched in one `update_window` and drawn in the next; a draw in
  the same callback would miss the lane's re-render. A notify, by contrast, dirties the
  view at once.
- **The first board frame (median of 5) came 597 ms from process start**, against
  379 ms for the focus view's first rail frame; the frame that first draws the loaded
  board took 60–80 ms (180 cards shaped cold). Private working set 55 MiB after load.
- **`perf` builds:** `--board-perf` (board view, mock only, no ticker) and
  `--live-perf`/`--startup-perf` with `--view focus`. Results:
  `gpui/results/perf-board.json` (five runs and their medians).

## Board: the card render pass

- **`window.refresh()` does bypass cached views (checked in gpui-pre 0.3.14).**
  `Window::refresh` sets `window.refreshing = true` and marks the window dirty
  (`window.rs`); `prepaint_view` (`view.rs`) reuses a cached view only when its bounds,
  content mask, text style and opacity match, it isn't in `dirty_views`, **and**
  `!window.refreshing`. So on a refresh every cached view renders again, whatever it was
  notified. `dispatch_event` calls `refresh()` after every mouse move while a drag is
  active (and on its mouse-up), and `Window::focus`/`blur` call it on every focus change,
  so a drag move, opening the dispatch menu and opening the tag filter all render every
  row, every lane and every card. Nothing the board notifies can avoid that, so the pass
  makes a card's render cheap instead.
- **What a card costs now.** A card's content (its `#id`, title, tags, "+N more",
  blocked pill, fly-in line and element ids, as `SharedString`s, and its states) is built
  once into an `Rc<CardContent>` and reused by every rebuild that would draw it the same
  (compared field by field, without allocating); the selection, the menu and the drag are
  `Copy` flags beside it. A lane's cards are an `Rc<[CardView]>`, kept when nothing in
  the lane changed, so props compare by pointer and a select, the menu or a drag's start
  and end patch only the lanes holding the cards they touch. Colours are `Hsla` in the
  theme's cached `Derived` (`BoardColors`, priorities included), so a render does no hex
  parsing, `color-mix` or conversion. A render is `Arc` clones and field reads.
- **Fewer elements per card.** A compact reserved card went from about 24 elements to
  11: the row's wrapper div is gone (its sizes are on the card), the head carries the
  `#id` as its own text (no wrapping div), the first badge takes `ml-auto` itself (no
  group div), the Claim button sits in the card with `self_start` (no row div), and the
  tags are one element, `Chips`, which lays out as a single node and paints each chip as
  a rounded quad and a shaped line. The caret and Release exist only while the card is
  hovered (Release keeps its space with an empty box, so the card doesn't change size);
  the caret also shows on the selected card and while its menu is open. Hover is tracked
  by the row or lane that draws the card (`on_hover`), so entering a card re-renders that
  one view; the `.group()` hover reveal (a group hitbox per card) is gone. Tests hover a
  card (`TestWindowExt::hover`) before clicking its caret or Release.
- **The priority rail stays a div.** GPUI has one border colour per element, so the rail
  can't be the card's left border while the other sides keep theirs; it is one
  absolutely placed leaf.
- **A compact card takes its width from its text.** Its natural width (the widest line,
  188–260 px, as `w-fit` gives in React) is measured with the window's text system the
  first time a content is drawn and kept on the content, so a refresh never measures it
  again and layout gets a definite width. A side lane's width is worked out again only
  when its text, its cards' contents, its filter or its collapse change, not for a drag's
  decision or hover, a selection or the menu.
- **The decision chip can't be re-rendered alone.** A cached view inside a view that
  re-renders renders too (the nesting rule above), so a thin wrapper for the lane's
  decision border and chip would still rebuild its cards. The board's own notifications
  during a drag were already cheap (about 1.3 ms a move); left as they are.
- **The tag filter** builds its list only inside the popover's content (which runs only
  while it is open) and makes its search field when it first opens. The popover gives
  the keyboard to the field it tracked when it was clicked open; on the first open the
  field is newer than that, so the lane focuses it once itself.
- **Smaller pieces:** the rows' bounds are recorded by index and copied only when they
  moved; test text is built only in builds whose tests read it (a `test_text` helper
  takes a closure); the perf- and test-only accessors sit in their own `cfg` impl
  blocks; the rail and the board share `AutoScroll` and `cancel_orphan_drag`.
- **Before and after** (release, `large`, five runs of each build interleaved, medians;
  `gpui/results/perf-board.json`): a whole-window redraw 17.7 → 8.1 ms; one row 1.57 →
  1.03 ms; the Open lane 3.9 → 2.0 ms; drag frames p50/p95 19.6/24.9 → 10.4/14.1 ms
  (about 51 → 96 fps), each move's draw 19.2 → 9.7 ms; the dispatch menu's open 22.1 →
  10.4 ms; the tag filter's open 21.1 → 12.5 ms and a key 5.1 → 3.6 ms; a
  `TasksChanged` draw 5.3 → 2.6 ms; private working set after settling 51.9 → 42.4 MiB.
  The machine ran faster than for the earlier recording (a whole-window redraw measured
  25.6 ms then, 17.7 ms now for the same build), so the two builds were run side by side.

## Focus view: the keystroke UI hop (frame read → painted)

- **GPUI on Windows draws only on `WM_PAINT`.** A `VSyncProvider` thread blocks in
  `DwmFlush`, then invalidates every window; the `WM_PAINT` that follows runs GPUI's
  request-frame callback (`gpui-pre-windows` `platform.rs` `begin_vsync_thread`,
  `events.rs` `draw_window`). `frame_waker`/`schedule_frame` are no-ops there, so a
  notify only marks the window dirty and waits for the next tick: ~2.4 ms p50 / 4.8 ms
  p95 of a keystroke's echo was that wait, against ~0.85 ms of draw CPU.
- **Eager present** (`gpui/app/src/present.rs`): a shown pane's applied output calls
  `InvalidateRect` on the window's HWND (raw-window-handle; GPUI doesn't re-export it).
  Windows synthesises the `WM_PAINT` once the queue is empty, and GPUI's own frame path
  draws and presents. No GPUI patch. Kicks are paced by the pane's own draws (its render
  stamps them) with the display's refresh interval (`Window::refresh_interval`, kept
  current through `observe_window_display`; 60 Hz when unknown): output within an
  interval of the last draw waits for one trailing kick at that draw plus the interval.
  A minimized or hidden window (`IsWindowVisible`/`IsIconic`) is never kicked; Windows
  has no occlusion signal, so a fully covered window still is. The shell drops the
  kicker from every pane when its window closes (`on_window_closed`), so a reused HWND
  value is never invalidated. Default on Windows; `--present vsync` keeps the old
  scheduling. Off Windows `EagerPresent` is an empty enum and every window draws at
  vsync.
- **The paint stamp flatters it.** The stamp is the next tick after the paint (an
  `on_next_frame` callback); after an eager draw that tick is ~0.7 ms away instead of a
  full interval, so `frame_read_to_painted` fell 6.3 → 2.4 ms while the estimated time to the
  glass (DWM's `qpcVBlank` sampled right after Present) fell 9.2 → 7.6 ms. The
  composed (DirectComposition, "Composed: Flip") window's DWM pipeline holds a frame
  ~6 ms after Present in either mode; the HWND swap chain
  (`GPUI_DISABLE_DIRECT_COMPOSITION=1`) gives the same. So the harness gates read → `Present`
  returned (`ui_read_to_presented`) and reports the stamped hops, and the typing suite
  checks the report's `env.present`.
- **`cx.defer` from `paint()` runs after Present**: draw and present share one
  `handle.update`, and effects flush when it ends. Handy for a "Present returned" stamp.
- **PresentMon:** the AMD-bundled copy runs unelevated (Performance Log Users) but leaves
  `DisplayLatency` `NA`; the NVIDIA FrameView copy exits 1 without elevation.
- **For the terminal feed and model work (byte-stream feed):** after a batch that applied
  output while the pane is shown, `TerminalPane::on_events` calls `EagerPresent::output`
  on the pane's kicker (`set_eager`); the pane's `render` calls `EagerPresent::drawn`.
  `feed` is untouched. A byte-stream feed keeps eager present as long as it ends each
  applied batch that way (once per batch, not per Frame). The frame trace
  (`PaneObserver::pump_woke`/`drawn`, `TerminalPane::on_drawn`, the element's
  `PaintTrace` and its deferred "presented" stamp, `LineCache::misses`, DWM's clock) is
  built only for tests and the `perf` feature; it keeps working as long as a batch
  stamps `pump_woke` before it applies anything.

## CI parity

- **GPUI's build needs, per OS (gpui-pre 0.3.14 through gpui-kit 0.11.0):**
  - Linux links `xkbcommon` and `xkbcommon-x11` (the `xkbcommon` crate's `#[link]`) and
    `xcb` (x11rb), and probes `fontconfig` through pkg-config even under clippy. Wayland,
    Vulkan and EGL are all dlopened, so their -dev packages aren't needed; neither is Xvfb,
    because every GPUI test runs on `TestAppContext`.
  - macOS needs nothing extra: gpui-kit turns on `runtime_shaders` (its `gpui_platform`
    dependency), so the Metal shaders compile when the app starts and the build never runs
    `xcrun metal`. The bundle's minimum is macOS 12.0, the version GPUI's shaders target.
  - Windows needs `fxc.exe` for release builds only (found through the SDK).
- **CI never compiled the shipping bin.** `--all-targets` unifies the dev-dependency
  `test-support` into the bins, so the plain build (no `Observed<E>` wrappers, no
  test-only items) had no CI coverage. CI now checks the plain, `perf` and `screenshot`
  bins separately.
- **Two Windows-only items were dead code elsewhere** under `warnings = "deny"`:
  `proc_stats::Memory` (built only by the Windows counters) and `PatchedBoot::bin` (read
  only by the Windows boot). Found by reading the code, because no non-Windows target is
  installed here; the first macOS/Linux CI run may find more.
- **Hosted runners can't gate perf:** no GPU (WARP), possibly no visible windows, a
  different machine. The release-check workflow runs a one-run, warn-only smoke into a
  throwaway baselines file.
- **Local dry run:** `pwsh scripts/ci-local.ps1` runs every Windows-runnable workflow step at
  `-j 4` plus a pinned, checksum-verified actionlint. Its drift guard parses each mirrored
  job's `run:` steps (one-line and block scalars, plus the local composite actions it uses) and
  checks both ways: each mirrored command must be a whole `run:` line of its own job, and each
  `cargo`/`yarn` line of those jobs must be mirrored or explicitly allowlisted. No YAML module
  ships with pwsh, so the parser is a small line-based one for the shapes the workflows use.
- **`biome ci` failed on a Windows checkout** (167 format errors): `core.autocrlf` gave CRLF
  working copies and biome wants LF, which CI's checkout has. Fixed at the root with a
  `.gitattributes` of `* text=auto eol=lf`: every blob was already LF, so renormalizing
  changed nothing, and checkouts are now LF on every OS. Existing Windows clones need one
  re-checkout of the tracked files to pick it up.
- **Feature-gated tests without rebuilding the world:** `cargo test -p keitora-gpui` or
  `--bin keitora-gpui` with the perf/screenshot features resolves shared dependencies
  (serde, futures, windows, the gpui stack) differently from the workspace build, so it
  rebuilds dozens of crates. `cargo test --workspace --bins --features ...` keeps the
  workspace resolution (one new test binary) and skips the library suites that already ran.
- **Two pre-existing test flakes under full parallel load**, one per run, neither touched
  here: `backend::herdr::tests::boot_with_nothing_remembered_starts_the_server` (the
  `Healthy` recovery event arrived after the assert; 0 of 15 failures alone) and
  `keitora-tasks` `factory::tests::factory_github_is_a_real_kind` (Access denied on a
  `%TEMP%` tempdir). The third full run was clean.

## Toasts

- **gpui-component's `Notification` doesn't fit React's toasts.** Every autohiding toast gets
  a fixed 5 s and an action turns autohide off; it always slides (400/200 ms) without a
  reduced-motion check, advances on a 50 ms timer while shown, has a global `max_items`
  rather than one per corner, and needs the window wrapped in `Root`. Once used, it also owns
  the app's system-notification response handler. A ~350-line layer of our own over a pure
  queue matched React row for row.
- **A paint layer above popups is `deferred(..).with_priority(n)`.** gpui-component's menus
  use `POPUP_PRIORITY = 100`, plus one per submenu level; its notification layer sits near 11.
  The toast layer uses 1000. Inside a deferred element, an `absolute` child with `size_full`
  still sizes against the parent it was laid out in (the window's root), so corners work.
- **Test windows start inactive** (`TestWindow::is_active` is false). Anything that pauses
  on an inactive window needs `window.activate_window()` in its test, and that activation
  draws a frame, which moved the focus suite's attach-timing tests along: activate per test,
  not in the shared rig. `VisualTestContext::from_window(..).deactivate_window()` covers the
  other direction.
- **Hover in tests** is `TestWindowExt::hover(id)`; leaving needs another element with an id
  and `.test_support()` to hover (an id alone isn't findable).
- **The rail answers each event's reads as one batch**, so a cold switch turns the project
  ready on `WorktreesChanged`, which re-reads no attention: the store still holds the old
  project's map. The attention watch reads only batches that carried an attention read. The
  first version of the test passed even without that guard, because worktree names repeat
  across the `large` fixtures; clearing the old project's attention first made it fail.
- **Python on Windows writes CRLF** (`open(.., 'w')` translates `\n`), and so did the edit
  tool here; `.gitattributes` normalises on commit, but rustfmt and the diff don't. Write
  with `newline='\n'`, and check with `tr -cd '\r' | wc -c` (Git Bash's `grep -c $'\r'`
  matches every line).

## Diff view

- **The first virtualised lists in the app.** The tree is a `uniform_list` (one row height) and
  the diff body a `list` with a `ListState`, which measures rows lazily so wrapped lines get
  their own heights. `ListState::reset` and a full `splice` drop the scroll anchor, so a
  same-file refresh saves `logical_scroll_top()` and puts it back with `scroll_to`. Overdraw is
  in pixels, not rows. `cx.processor(..)` turns a view method into the `'static` item closure
  both lists want.
- **Only drawn rows are findable in tests.** `try_find(id)` sees what the uniform list drew,
  so a test that clicks a file row below the fold fails with "missing ElementId"; select it
  through the view instead.
- **`test_text` erases the element.** It returns an `ObservedText` wrapper, so it must end a
  builder chain (`.on_click` after it no longer compiles). The diff view's `.tt(|| text)` helper
  returns an `AnyElement` and builds the text only in test and screenshot builds.
- **One border colour per element.** The inline row's 2 px coloured left edge and the side-by-side
  halves' divider can't share a div, so the divider is its own 1 px element.
- **Styled runs for a struck-through prefix.** A rename's old label (struck through) and the new
  name are one `StyledText` with two `TextRun`s, so the row truncates as one label instead of
  overflowing as two children.
- **The bash tool's heredocs choke on some mixes of quotes and backslashes** (`unexpected EOF
  while looking for matching ''`). Writing an edit spec to a file and applying it with a small
  script avoided it; a Python `'''…\u{2014}…'''` literal also needs to be raw.

## Dialogs

- **`close_dialog` closes the newest dialog, with no close-by-id**, and programmatic closes
  (`close_dialog`, `close_all_dialogs`) run none of the dialog's callbacks. Late work closing
  "its" dialog could close a newer one, so the app's host keeps one dialog open per window,
  queues the rest, and checks a token before closing.
- **The builder is re-run on every render of the dialog layer**, so `keyboard(..)` and
  `overlay_closable(..)` are read per build: a busy flag must live outside the builder and the
  layer must re-render when it changes (an entity view's own `notify`, or
  `window.refresh()`).
- **Defaults that differ from React's dialogs:** a ✕ close button (`close_button(false)`),
  placed at 10 % from the top (`centered()`), and a theme overlay of 5 % (light) / 20 % (dark)
  black, where React dims 55 % (`Theme::global_mut(cx).overlay`, re-applied after a theme
  change).
- **No accessible name.** The base dialog has `accessibility_label`, but the component's
  base host is private and its surface is built inside `RenderOnce`, so the app can't reach
  it. Fixed by the accessibility pass's vendored patch (`perf/gpui-patches/gpui-component/`).
- **Priority drift.** Dialog `n` paints at `11 + n` with a window-lifetime id counter; after
  about 90 dialogs in one window one would paint above popups, after about 990 above toasts.
  Not fixed here (an upstream report: priority from the stack index).
- **`on_ok` and the Enter key.** Enter dispatches the dialog's `Confirm` action, and a
  single-line `Input`'s Enter propagates to it after emitting `PressEnter`. Subscribing to
  `PressEnter` as well would submit twice.
- **`InputState::value()` takes no `cx`** in this version, and `focus_handle` comes from
  `Focusable` (import it).
- **A `RefMut` held across an `.await` in a test** (`sink.borrow_mut().push(fut.await)`)
  panics with "already mutably borrowed" the first time anything else reads the cell: await
  first, then borrow.
- **Screenshots and the image viewer.** The backdrop's dim was in the PNG (a white pixel
  read 115) though the preview looked undimmed; check pixels rather than the preview.

## Task inspector and task form

- **The mock couldn't hold a finished dependency.** Its tasks carried `blocked_by`/`blocks`
  lists by hand, and the fixture check refused an edge to a done task, so the inspector's ✓,
  "what finishing unblocks" and the delete refusal had nothing to read. The store keeps edges
  (`task_deps`) and derives the lists; the mock now does the same (`ProjectFixture.deps`).
- **An identical snapshot moves nothing.** The board's change flags stay empty when a read
  equals the last one, but a write that changed only the activity (an edit saved unchanged)
  must still refresh the inspector; the board keeps its own revision, bumped on every applied
  read.
- **The panel narrows the rows.** At 1280 px with the rail and the panel, a row fits one card;
  the board tests that click later cards needed a wider window (1600 px).
- **Keys in a form inside a dialog.** The dialog's bindings (Enter → confirm, Escape → cancel)
  run before any key-down listener, so a suggestion list must take the input's own actions
  with `capture_action`. `InputState` has no multi-line mode in this version (`TextareaState`
  does), and the input stops its own mouse-down (listen in the capture phase).
- **An absolute list inside the dialog is clipped** by its scroll area; a
  `deferred(anchored(..))` overlay isn't.
- **Substring matches surprise**: "accessibility" matches "b" (React's filter is a substring
  match too), so a test that types "b" and expects "build" first fails honestly.
- **A focus set right after `open_dialog` lands later** than a click made at once in a test;
  tests type into the first field before clicking another.

## Packaging

- **cargo-packager's CLI `--config <file>` changes how paths resolve.** Relative paths resolve
  against the config file's folder, `--release` is ignored, and the Cargo-metadata defaults
  (version, binaries folder) stop applying. A JSON key typo fails the parse (`deny_unknown_fields`;
  it's `installMode`, not `install-mode`). Using the crate as a library with a typed `Config`
  avoids all of it; its nested configs are `#[non_exhaustive]`, so build them with `new()` and
  assign fields.
- **The packager Authenticode-signs the binary in `binaries_dir` in place**, so point it at a copy.
- **The generated NSIS script is UTF-16**: `iconv -f UTF-16` before grepping it.
- **`SigningConfig.password: None` prompts on stdin**; always pass a password (`""` for none).
- **cargo-packager's updater signatures carry no signed version** (trusted comment
  `timestamp:…\tfile:…`); tauri-plugin-updater accepts them unless `require_signed_version` is on.
- **GPUI's Windows window takes its icon from the exe's resource 1**; without a `build.rs` that
  embeds one, the window and taskbar show the default icon.

## Banners and overlays

- **A cached view is laid out at the style its parent gives it, never at its content.**
  gpui-fast lays a cached view's root out from the cached style alone (it skips rendering the
  contents to measure them), then lays the content out inside those bounds. The banner stack was
  drawn `.cached(w_full())`, so it always had zero height: the strips painted under the body, and
  the headless tests still found them by id (their bounds overflow the zero-height box), so
  nothing failed. Only the screenshots showed it. The stack now measures its strips with an
  absolute `canvas` each time it renders, emits `Resized` when the height changes, and the shell
  lays it out at that height (a frame late). A test now compares the pane's top before and after
  a banner. Any cached view whose size comes from its content needs the same treatment, or must
  be drawn uncached.
- **No `position: sticky`.** The perf overlay's title, machine stats and column header are a fixed
  head outside the scrolling rows; React scrolls the head away and keeps only the column header
  sticky. Matching it would mean placing a header by hand against the scroll offset.
- **No backdrop blur.** The help's backdrop draws React's colour (`rgba(10,12,16,.62)`) and skips
  the 2 px blur; GPUI has no backdrop filter.
- **`?` as a keystroke.** A US layout on Windows delivers `?` as `shift-/` with `key_char` `?`
  (`shift-/->?` in `Keystroke::parse`), and GPUI tries a keystroke's `key_char` first, so it
  matches a binding written as `"?"`: the help's binding needs no `shift-/` and no per-layout
  table. Whether a non-US layout does the same is a live smoke still
  owed.
- **Demos through the app's own paths.** The `--demo` setups drive the mock's hooks and the app's
  stores (`install`, `toggle_perf`, `open_help`) in phases with a settle after each, rather than
  setting view state directly, so a screenshot shows what the app would draw. The perf demos wait
  for the lease's subscribe (`scripts_active`) before `perf_sample_now`, which does nothing until
  the sampler is on.

## Keymap

- **A handled keydown never types.** On Windows a key could act twice, as a binding on
  `WM_KEYDOWN` and as text on `WM_CHAR`. GPUI's loop runs `translate_accelerator` (the
  keydown dispatch) first and calls `TranslateMessage`, which makes the `WM_CHAR`, only when
  nothing handled the key. So a binding or a key-down handler that stops propagation is the
  only input; a listener that acts and then propagates would let the character through, so
  the keymap's dispatcher never propagates, even when a binding's rule says no (React also
  keeps those chords from the terminal). The test platform's `dispatch_keystroke` follows
  the same rule.
- **Windows' keystroke shapes.** Shift is folded into OEM **and digit** keys
  (Ctrl+Shift+= arrives as `ctrl-+`, Ctrl+Shift+- as `ctrl-_`, Ctrl+Shift+1 as `ctrl-!`,
  Shift+/ as `?`), kept on letters (`ctrl-shift-d`), and Ctrl+letter carries no character.
  The keymap tests type keystrokes in these shapes. On Windows a keystroke whose character
  differs from its key matches an unmodified binding by the character, whatever its
  modifiers: an AltGr chord typing `?` opens the help outside text fields.
- **Text fields keep their chords.** gpui_base's `Input` binds Ctrl+Left/Right (word
  movement; all four Cmd+arrows on macOS) and Tab in its own deeper context, so inside a
  field those win over the shell's project chords and the root's focus traversal.
- **Rail and shell both bind Ctrl+1..9.** The rail binds them for a rail that is the
  window's root; inside the shell its deeper binding fires first, so the hosted rail
  `propagate()`s and the shell's dispatcher runs.
- **The keymap is one table.** `KeyBinding::new` needs `&'static str`, so the keystroke
  lists are `const` slices built with `chord!` (a const `if cfg!`), and `bind_keys` loads
  boxed actions with `KeyBinding::load`. A test checks every keystroke against the React
  notation the help draws.

## Render budget: scene pulses and the patched Windows platform

- **Scene animation works for the pulses.** Each pulse is a stack of SVG sprites with one
  `TimedTransformation` on GPUI's shared clock (alpha, `.alternate()`, `EaseInOut`,
  `with_max_fps(15)`), and the pane's attach spinner is a scene rotation. No view
  re-renders: pulsing groups went from ~135 group renders/s to 0, and the pulse CPU from
  ~13% to ~3% of a core. Reduced motion draws the static quads instead, since an animated
  sprite at rest is not the static look.
- **Glows are pre-blurred SVGs** (`feGaussianBlur`, `filterUnits="userSpaceOnUse"`, a
  padded canvas), since a sprite can't carry a box shadow. resvg rasterises them cleanly.
  The CSS σ is blur / 2, but GPUI's `BoxShadow::blur_radius` is σ itself (see above), so
  sprites and the static box shadows differ in width.
- **The frame pacer still wakes at the display rate.** With an animated sprite on screen,
  GPUI's pacer (`window.rs`) defers each capped frame with `schedule_frame` +
  `wake_platform`, so the window gets a `WM_PAINT` every vblank (~240/s here) and presents
  only at the sprite cap (~15/s). The fix is in `gpui-pre` itself and is not done.
- **Windows platform patches are vendored** (`gpui/vendor/gpui-pre-windows`, built by
  `perf/gpui-patches/apply.ps1`, checked with `-Check`). `0001-demand-driven-vsync`: the
  vsync thread invalidates only windows that asked for a frame (with a 250 ms linger) and
  parks otherwise, so an idle window costs ~0.2% CPU instead of ~2.5%
  (`KEITORA_GPUI_VSYNC=always` restores upstream). `0002-early-directx-devices`:
  `D3D11CreateDevice` (the NVIDIA driver load, ~200 ms) starts on a thread at the top of
  `WindowsPlatform::new` and `run` joins it, saving ~40–60 ms of startup
  (`KEITORA_GPUI_DEVICES=serial` restores upstream). Each perf report records the patch
  list and the vsync mode under `env`. macOS and Linux are untouched: their platforms
  already draw on demand.

## Self-updater

- **The test scheduler refuses foreign wakes.** GPUI's `TestAppContext` panics ("Detected
  activity on thread …") when a future it polls is woken from another OS thread. The release
  updater does its network and install work on its own threads, so the app-level end-to-end
  test wraps it in an adapter that finishes each call on the test thread and relays its events
  from there. The real executors accept such wakes.
- **macOS-only code is type-checked here, not run.** The bundle swap's `renamex_np(RENAME_SWAP)`
  path and the `open -n` reopen are macOS-only: `scripts/cross-check.ps1 -Target macos` checks
  and lints them from Windows, and CI's macOS job is the first to build and test them. The
  swap's rename fallback and every path guard are platform-neutral and tested on Windows.
- **cargo-packager's `.sig` can't be published as is.** Its trusted comment names the file it
  built (`keitora-gpui_…`) and no version; the updater needs the published name and the version
  bound, so the release job re-signs after renaming.
- **ureq follows redirects itself unless told not to.** With `redirects(0)` a 3xx comes back as
  an `Ok` response, which lets the updater check each hop's scheme and host before following it.

## Bundled keitora-herdr (managed server)

- **The fork's tests never copy a Windows system binary** (endpoint protection flags a renamed
  shell running a batch file). Its plugin pane path test and relative executable test copied
  `cmd.exe` and `where.exe`; since fork commit `f39ce42` they copy their own test binary, beside
  it, and run it as a probe test. Running the fork's tests from a lane: strip every inherited
  `HERDR_*` (the lane's shell sits in a live herdr pane), point `XDG_CONFIG_HOME` and
  `XDG_STATE_HOME` at scratch folders, and unset `NoDefaultCurrentDirectoryInExePath` (the agent
  shell sets it, and `cmd.exe` then won't run a batch file from its own folder, which the
  `PATH` and default slots rely on): `cargo test -p herdr --bin keitora-herdr -- <names>`.
- **libghostty-vt's build script wants a Windows path to Zig.** Under Git Bash a Zig folder on
  `PATH` in MSYS form isn't found; it reads `ZIG` (the exe's Windows path) too, which the fork
  build script sets.
- **A Windows pane's `PATH` comes from the registry.** portable-pty rebuilds each pane's env from
  the registry `Path`, so a `PATH` set on the server never reaches a pane; the fork itself puts
  its own folder first in `apply_pane_base_env`.
- **The server's PID without a protocol change.** `status server --json` carries no PID, so the
  app asks the named pipe for its server (`GetNamedPipeServerProcessId`) and checks that process's
  image path is the bundled exe before adopting or stopping anything on the managed socket.
- **The installer template is vendored.** cargo-packager 0.11.8 has no pre-uninstall hook and runs
  `preinstall_section` before its running-app check, so the stop-and-clear lives in a copy of its
  template with marked blocks, checked against a pristine copy.
- **The isolated harness's layout.** Isolated servers keep their socket and config file under
  `config\herdr` whatever the build; the managed home uses `config\keitora-herdr`.

## Accessibility (AccessKit)

- **Built in, but only half the setters.** GPUI 0.3.14 ships the AccessKit Windows adapter
  and `div().id(..).role(..).aria_label(..)`, `aria_expanded`, `aria_selected`, `aria_toggled`,
  `aria_description`. There's no setter for live regions, modal or disabled: the app's
  `a11y::A11yFlags` writes them in `write_a11y_info` (gpui-base's `A11yDisabled` pattern), and
  a node exists only for an element with both an id and a role.
- **Cached views drop their nodes.** `reuse_prepaint` replays hitboxes, focus and the rest,
  but not a11y nodes, so a reused cached view's nodes vanish from the tree on that frame
  (focus falls to the window, live regions re-announce). The app draws every cached view
  uncached while a UIA client is attached (`a11y::cached_view`); the real fix is replaying
  the node range in `gpui-pre`'s `view.rs` (a follow-up). Measured: with a client attached,
  every rail group renders twice per terminal output batch.
- **Never on in tests.** The test platform doesn't implement `a11y_init`, so
  `is_a11y_active()` is always false and `debug_a11y_tree_json()` is `None`. gpui-base's
  `.test_support()` observation reads role, label, description, states and focus straight
  from elements, which is what the tests use; `.test_support()` must come **before**
  `track_focus` for `focused()` to work, and flags before `.test_support()`.
- **Windows never turns it off.** The adapter starts on the first UIA request (Narrator,
  Inspect, Voice Access, any automation client) and GPUI drops the deactivation callback.
- **Every tracked focus handle costs a tab-stop insert per drawn frame**, painted or
  replayed. The rail's lane buttons track theirs only while the keyboard is in the rail.
- **`focus_visible` needs keyboard mode**, which only a key press sets: a screenshot run
  dispatches a keystroke first (`--demo keys:rail`, `keys:transfer`).
- **Upstream gaps left as they are:** menu separators are unnamed menu items (Radix's are
  `separator`s); disabled menu items aren't marked disabled; dialog footer buttons aren't
  Tab stops by the app's own design (the surface keeps the keyboard).

## Settings drawer

- **`focus_trap` hides the element it wraps from the test observation.** The wrapped
  element's id (and its `.test_support()`) no longer registers, so the drawer puts the trap
  on a plain wrapper around its backdrop.
- **A focus move refreshes the whole window**, and so does the first key after one,
  whatever has the keyboard (a pane too): every cached view re-renders once. The drawer's
  render-count test counts from after them; Tab inside the drawer is checked separately.
- **`ScrollHandle::scroll_to_top_of_item` puts the item at the viewport's top edge**, not
  at the body's padding (as `scrollIntoView({ block: "start" })` does), and applies at the
  next prepaint, so a cached view must be notified for it to land.
- **Seeding a text field needs a window.** `InputState::set_value` takes `&mut Window`, so
  the form's reads land through `spawn_in` / `update_in`, and every input (a dispatch step
  row too) is made where a window is at hand.
- **A drop line without a layout shift.** `drag_over` refines the hovered row's style, and
  one element has one border colour: each step row keeps 2 px of padding top and bottom,
  and the drag swaps the landing side's padding for a 2 px accent border.
- **`Alt+Up` / `Alt+Down` aren't the input's.** gpui_base binds `Ctrl+Alt+arrows` (add a
  cursor) but not `Alt+arrows`, so a row's own key context binds them and the row takes
  them with `capture_action` before the input sees the keystroke.
- **gpui-component's `Select` brings its own field look.** It draws the theme's input
  background and its size's text (larger than the drawer's 13 px), so a select beside our
  `Input`s stood out, most of all in the palettes. It is `Styled` and its refinement lands
  after its own background, so the drawer's `field_look` (bg-3, line border, chip radius,
  13 px) styles selects and inputs alike.
- **A dimmed light screenshot can look undimmed in an image preview.** The backdrop is in
  the pixels (light `bg-0` reads `(115,115,115)` under it); check with PIL before "fixing"
  the overlay.
- **The drawer outgrows the test window.** With every section in, Appearance and Health
  sit below a short window's fold, and a click needs its target on screen: the drawer's
  rig tests use a tall window.

## macOS and Linux

- **The macOS platform didn't compile on the pinned toolchain.** `gpui-pre-macos 0.3.14` calls
  `Option::map_or_default`, still unstable on 1.96.1 (rust#138099): nothing caught it because
  CI's macOS leg had never run on a tree with `gpui/`. It is vendored with a one-patch set
  (`perf/gpui-patches/gpui-pre-macos/`), as the core and Windows crates are; drop the patch once
  the API is stable on the pinned toolchain.
- **Cross-target checks from Windows need three shims, all check-only.**
  `scripts/cross-check.ps1 -Target macos|linux [-Clippy]` runs `cargo check`/clippy for
  `aarch64-apple-darwin` or `x86_64-unknown-linux-gnu` with no SDK: a stand-in C compiler and
  archiver for cc-built deps (`ring`, `libsqlite3-sys`; a check never links), the
  `RUST_FONTCONFIG_DLOPEN` switch on Linux, and an empty `stitched_shaders.metal` (the source
  the runtime-shaders build embeds) for gpui-pre-apple, whose build script is gated on the
  *host* OS and so writes nothing on Windows. The Tauri app is left out (its Linux stack needs pkg-config). Nothing is linked or
  run, so the per-OS tests (`cfg(unix)`, `cfg(target_os = …)`) run in CI only.
- **WSL can't build GPUI here.** The Ubuntu WSL has cargo but no C compiler or pkg-config, and
  the lanes install no system packages: the Linux smoke is a written step list
  (`plans/0107-gpui-macos-linux/smoke.md`). CI's Linux leg builds natively but stays
  `continue-on-error` (Linux gets a smoke, not parity).
- **The app's data folder on macOS is `~/.local/state/com.keitora.gpui-preview`**
  (`$XDG_STATE_HOME` when set; `shell/identity.rs`), not `~/Library/Application Support`.
- **Unix socket paths have a hard limit (104 bytes on macOS, 108 on Linux).** The fork binds
  `<stem>-client.sock` beside the API socket and has no fallback for a long path, so when the
  client socket under the managed home's config folder would pass 103 bytes, the API socket is
  `s.sock` at the home's top instead, and a home too long even for that is refused. The sockets
  never leave the home: a per-user `/tmp` folder is emptied by macOS's daily cleanup, and
  `$XDG_RUNTIME_DIR` differs between a desktop and an ssh launch, which would let two launches
  each start a server on one home. The single-instance lock and its socket (`i-<hash>.sock`)
  live in the data folder for the same reasons.
- **The Unix isolation checks needed Unix paths.** `IsolatedTarget` judged a home absolute only
  in the Windows sense (`X:\` or UNC) and refused live homes only under `USERPROFILE`; on Unix
  it now also takes `Path::is_absolute` and refuses `$HOME/.keitora` and `$HOME/.herdr`.
  Process images compare case-insensitively on Windows only.
- **A macOS update reopens the app before the old copy has quit.** The single-instance lock
  would make the reopened copy a "later launch" that hands off to the quitting one and exits,
  so the lock and socket are given up just before the reopen.
- **A spawned server is a child: reap it.** On Unix an exited child the app never `wait`s on is
  a zombie that `kill(pid, 0)` reports alive, which would stall every stop for its full timeout.
  The managed spawn hands the child to a reaper thread that records the exit.
- **The bundled build sits in `Contents/Resources/herdr` in the app bundle.** cargo-packager has
  no files map: `resources` land under `Contents/Resources`, `external_binaries` only flat in
  `Contents/MacOS` (which holds the app, never to be on a pane's `PATH`). The packager signs
  every Mach-O it finds there, deepest first, before the app, so the bundled build needs no
  separate signing step on macOS.
- **Gatekeeper's AppTranslocation moves a quarantined app on every launch.** Its managed server
  would look like another program's after a relaunch, so a translocated or disk-image copy gets
  no managed server (the updater's own location check and message).
- **macOS keeps a windowless app running.** This app has one window, so on macOS it quits with
  it (deferred, so an update's close-then-swap finishes first) and a Dock click relaunches it.
- **What stays Windows-only (`not_yet` elsewhere):** the eager present (GPUI's macOS and Linux
  platforms already present on demand), the window-state work-area offset, the isolated perf
  harness and live perf counters, the Linux badge and reduced-motion setting, Linux packaging
  and updates, an Intel macOS update channel, and a macOS keitora-herdr in the release (the
  release builds the fork on Windows only, so a macOS release bundles none yet). The general
  path folding (`normalize_path`) stays Windows-shaped on every OS; the managed server's own
  image comparison is exact on Unix.
- **Tests with Windows-shaped paths run on every OS.** The first macOS and Linux CI runs are the
  first to run the workspace's tests there; tests that hard-code `C:\…` paths outside the code
  this port touched may need `cfg(windows)` or a Unix twin.

## Sandbox resolution

- **A sandboxed run resolved the user's `~/.keitora` for a project without a `keitora.toml`.**
  `effective_config` fell back to the scaffold, whose task DB and worktrees live under
  `~/.keitora/<name>`, and `expand_tilde` expands `~` against the real home in a production
  build (only the test-build guard redirected it). The app never sets `KEITORA_HOME` in its own
  process (the sandbox travels as explicit paths), so nothing else stopped it. Now the app
  confines its process to the sandbox before it opens one (`confine_to_sandbox`, a once-per-
  process `ResolvePolicy::Sandbox`): no scaffold, no `~` path, no path that leaves the sandbox;
  such a project is refused, checked on the paths as written before anything is expanded, and
  the sandbox's registry check reports it. The live home and the Tauri app keep resolving
  file-less projects as before (they are a supported way to register a project).
- **The registry's `db_path` override was applied after the default was expanded.** The raw
  load (`ProjectConfig::load_raw`) lets every override land before any path is resolved.
- **A sandbox pane's CLI and hooks get `KEITORA_HOME` and `KEITORA_CONFIG_HOME`, not `HOME`.**
  With both set, `~/.keitora` follows `KEITORA_HOME`, so they stay in the sandbox too (the pane
  env is an allowlist of exactly those plus `PATH`, so no marker of its own was added). A
  `KEITORA_HOME` on its own (a user's) leaves `~` the user's home, as the Tauri app and the CLI
  have always read it.
- **The sandbox policy checks everything a project names,** not only its task DB and worktrees
  folder: its root, every worktree path, tool paths (a bare tool name is a `PATH` lookup) and a
  GitHub sidecar; and the resolved DB and worktrees folder again once links are followed.
- **Proving a path was never resolved:** test builds record every `~` expansion
  (`recorded_home_expansions`); the production-path test runs in its own test binary so no
  other test's expansions reach the record.

