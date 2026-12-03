# 0091 — GPUI perf: whole-app render and idle budget

## Goal

Make the frame cost of what isn't being touched approach zero in the GPUI app (`gpui/app`), and
meet the P8 budgets from `plans/gpui-poc-completion.md` where the platform allows:

| Budget (P8) | Today (trunk `f8440ba`, this session, `--runs 3`) |
|---|---|
| Idle CPU < 1% with no pulses | `rail-idle-reduced` **2.34%** |
| First frame < 300 ms | rail-normal **380**, rail-large 385, focus-large 386, board **421** ms |
| Memory < 60 MiB, every surface loaded | not measured as such; the largest suite is board 42.6 MiB |
| 10% regression gate | the unchanged tree **fails** it this session: rail tick apply +22%, tick draw +29%, focus tick draw +28% (machine load) |

Plus: one pulse timer for the whole app, the work dot animated in the scene without re-rendering its
group, cheaper refresh-driven redraws on the board, rail and pane, startup off the critical path,
memory trimmed, and a verdict on the rail drift in `plans/0088-gpui-perf-harness/baseline-drift.md`.

## What the research found

Two read-only sweeps (idle/startup/memory/redraw; git archaeology of the drift) plus a reading of
GPUI's frame loop. File references are to trunk `f8440ba`.

1. **Every pulsing group re-renders its whole subtree, and its ancestors, at 15 fps.** `GroupView`
   wraps its card in `with_animation(motion::driver())` (`group.rs:456-464`), and the pulses read
   `motion::levels_now` in render. GPUI marks every ancestor of a notified view dirty
   (`gpui-pre window.rs:2563 mark_view_dirty`), so each pulse frame also re-renders the rail root
   (and the shell in focus view); only sibling cached groups are reused. That is the
   `live.group_renders_per_s` ≈ 152/s and most of `rail-live-large`'s 15.7% CPU.
2. **GPUI-pre has scene animation.** `svg().with_timed_transformation(TimedTransformation)`
   (`gpui-pre elements/svg.rs:83`) paints an SVG once; on later frames the window moves or fades
   the sprite in the scene it already has (`Scene::advance_animations`, `scene.rs:120`) and only
   presents, with no re-render. It is phase-locked to the app's shared clock
   (`synced_animation_epoch`), rate-capped per sprite (`with_max_fps`), survives cached-view paint
   reuse (`Scene::replay`, `scene.rs:286-295`), and is skipped under `reduce_motion` (drawn at its
   `from` pose). The window asks for frames only while the scene holds animated sprites
   (`scene_animation_interval`, `window.rs:1980-2000, 3928`). This is the "SVG/scene animation" the
   plan names, and it makes the window's frame loop the app's only pulse clock.
3. **The idle floor is GPUI's Windows vsync thread.** `VSyncProvider` wakes on every vblank
   (`DwmFlush`, 240 Hz here) and calls `RedrawWindow(RDW_INVALIDATE)` on **every** window,
   unconditionally (`gpui-pre-windows platform.rs:441-482`). Each becomes a `WM_PAINT` that runs
   GPUI's frame callback, which borrows the app twice even with no demand (`window.rs:1959, 2105`).
   The Windows window implements neither `frame_waker` nor `schedule_frame` (`platform.rs:1348,
   1411` defaults), which macOS uses to pause its display link while idle
   (`gpui-pre-macos window.rs:2228-2241`). The app's own idle sources are cheap: the 2.5 s activity
   poll (`rail.rs:280-289`), which never notifies on an unchanged mock; no cursor blink; toasts and
   pane timers are one-shot.
4. **The pane spinner re-renders the pane every frame** while attaching: `with_animation(...
   .repeat())` with no fps cap (`focus/pane.rs:1659-1665`).
5. **A tick is a full recompute plus a rail-root render.** Any changed update runs
   `RailStore::recompute` (`store.rs:1184-1265`: clones every session, attention, overview and
   activity into fresh maps, rebuilds every `GroupModel`). `DaemonStats` changes on every mock tick
   (`mock.rs:929-952`), and it only feeds the dock, yet it costs the full recompute and re-renders
   the rail root through the dock (`rail.rs:487-489`). Each changed group's `set_props` rebuilds
   its whole `Cache` (`group.rs:279-318, 359-363`: palette, monogram, 7 ids, every lane's labels;
   ~150–220 allocations per group). `RailView::sync` builds `focus_target()` and `board_inputs()`
   on every apply (`rail.rs:447-456`, `store.rs:750-783`), and `board_inputs` deep-clones every
   active session even when nothing listens.
6. **The focus pane's refresh always notifies the shell** (`focus/mod.rs:623`), even when its
   guarded setters changed nothing (`focus/pane.rs:597-633`).
7. **Startup** runs, before the first frame: `gpui_component::init` (theme registry parse plus a
   `Theme::change`), ~1.9 MB of TTFs registered with DirectWrite (`assets.rs:16-28`), a **second**
   `Theme::change` (`main.rs:169`), the mock scenario build, `cleanup_clip_dir`'s filesystem scan
   (`main.rs:268-275`), a 473×431 PNG decode plus copy for the TopBar mark (`focus/topbar.rs:80-89`),
   and `FocusShell::new` building the whole `BoardView` eagerly even in focus view
   (`focus/mod.rs:316-319`). There is no breakdown of where the ~380 ms goes; `first_frame_ms` is
   process age two frames after `loaded` (`live_perf.rs:262-286`); the board stamps one frame after
   (`board_perf.rs:213-233`), so the board's number is not comparable with the rail's.
8. **Memory** is within budget everywhere measured (max 42.6 MiB), but no suite loads every surface.
   Known fat: the decoded brand mark (~815 KB + a 169 KB copy, `topbar.rs:85`), the board built in
   focus view, the mock's 200-task board held twice (`board/store.rs:332, 354`).
9. **Rail drift (archaeology).** The historical values come from `e332d08` (`perf-rail.json`: one
   20 s run, older 12×8 `large`, throttle on) and `b3bcae9` (`FRICTION.md:336-354`, the drag, two
   runs). The same era's own re-measures put apply at 0.15–0.19 ms and tick draw at 0.93–1.33 ms,
   so 0.14 / 0.545 were low outliers. Since then `e2b21f7` grew the active group from 8 to 12
   lanes with task rows (the group that changes every tick and stays open in the drag), and
   `a9cb841` moved `Cache::new` from render into `set_props`, i.e. into the timed apply. Real added
   per-tick code: `board_inputs()` / `focus_target()` on every sync (`0d2086d`, `bb64926`) and,
   minor, `watch_attention` (`942e82c`). `group.rs`'s render has not changed since `b3bcae9`.

## Scope

**In:**
- Rail pulses (work dots, needs-input ring, needs-input block) drawn as scene-animated SVG sprites;
  the per-group animation driver, `levels_now` and `PulseEpoch` removed. The pane spinner moved to
  a scene rotation.
- A vendored patch to `gpui-pre-windows` so an idle window gets no frames: demand-driven vsync.
- Rail tick path: daemon-only updates skip the group recompute, the dock as its own cached view,
  incremental group caches, `focus_target`/`board_inputs` only on relevant change, the shell
  notified only when the pane changed.
- Startup: phase stamps in the startup report, then the measured costs moved off the critical path
  (lazy board, single theme build, deferred clip cleanup, a right-sized brand mark, fonts as
  measured).
- Memory: an every-surface measurement, plus the trims above.
- Harness: the suite changes these need (below), before/after in `plans/0091-gpui-render-budget/perf.md`,
  and the drift verdict.

**Out:**
- The terminal pane's feed and paint (`TerminalPane::feed`, `scroll_seam.rs`, the eager-present
  contract in `present.rs`): task #86 owns them. Nothing here changes how panes are fed or painted.
- The board's one-shot ready pulse and fly-in fade (`board/row.rs`): an opacity over a row of cards,
  600 ms once, not a looping pulse. They keep their per-row driver.
- Keystroke latency (#89's area) beyond not regressing it.
- Upstreaming the GPUI patch (the user offers PRs, per ADR-0003).

## Decisions

| # | Decision |
|---|---|
| D1 | **Scene-animated pulses.** Each pulsing element becomes a stack of SVG sprites with one shared `TimedTransformation` (period from `motion`, `.alternate()`, `Easing::EaseInOut`, `with_max_fps(PULSE_FPS)`): `alternate` + per-half ease is exactly `pulse_level`. **Work dot** (`laneWorkDotPulse`, opacity 1 → 0.4): a filled-circle SVG in the dot colour, plus, when glowing, a blurred-circle SVG in `accent2` under it; both fade 1 → 0.4 (CSS opacity covers the shadow too). **Needs-input ring and block** (`blockPulse`, opacity 1 → 0.55, shadow 0 → `11px 1px`): the shape sprite fades 1 → 0.55 and a pre-blurred glow sprite (the CSS peak, `11px 1px`) fades **0 → 1**; the ring's static `2px` ring sprite fades with the shape. Under reduced motion the existing static quads draw instead (the static look is not the `from` pose). The shapes are static SVG assets sized to the metrics, coloured by `text_color`; a block keeps its Ctrl-hint digits as normal text above the sprites. |
| D2 | **One clock.** With D1 no group carries an `Animation`; `motion::driver()`/`idle()`, `levels_now`, `Levels`, `PulseEpoch` and the `pulse` ids go from the rail. The window's frame loop, at the fastest sprite cap (`PULSE_FPS`, 15), is the only pulse clock, phase-locked on GPUI's `synced_animation_epoch`. `motion::pulses` stays as the model-side count. The board's one-shot row driver is the only `Animation` left outside the pane. |
| D3 | **Pane spinner** becomes `TimedTransformation::rotation(900 ms, …)` capped at 30 fps; under reduced motion it stays static (GPUI's svg already skips the animation). The overlay is not the feed or paint path; noted in coordination anyway. |
| D4 | **Demand-driven vsync on Windows**, as a vendored patch to `gpui-pre-windows 0.3.14` (ADR-0003). Each tracked window gets a shared `frame_demand` flag; `WindowsWindow::frame_waker()` and `schedule_frame()` set it and unpark the vsync thread. The vsync thread invalidates only windows whose flag it consumes, and keeps invalidating a window for a **linger** of 250 ms after its last demand (covers GPUI's keep-presenting-after-high-rate-input and any path that re-arms only on the next vblank). With no demand anywhere it parks (`park_timeout`, 1 s, which also bounds the device-lost check). OS-sent `WM_PAINT` (resize, expose) and the app's eager present (`present.rs`'s own `RedrawWindow`) are unaffected. A kill switch `KEITORA_GPUI_VSYNC=always` restores upstream behaviour. Carried as: the full patched crate under `gpui/vendor/gpui-pre-windows/` (Apache-2.0 `LICENSE-APACHE` and a `PATCHED.md` naming the patch), the diff as `perf/gpui-patches/0001-*.patch`, a `perf/gpui-patches/README.md` + `apply.ps1` that rebuilds the vendored copy from the registry source, and `[patch.crates-io] gpui-pre-windows = { path = … }` in the root `Cargo.toml`. |
| D5 | **Daemon-only updates stay out of the groups.** `RailStore::apply_all` classifies a batch: when only `DaemonStats`/daemon status changed, it updates the dock props and skips `recompute`'s group rebuild. The dock becomes its own `RailDock` entity drawn `.cached()`, so a stats change re-renders the dock alone, not the rail root. |
| D6 | **Incremental group caches.** `GroupView::set_props` keeps per-lane `LaneLabels` (ids and labels) when the lane's name and `LaneModel` are unchanged, and the group-level ids/monogram/palette when the key and theme are unchanged; only `head`, `pulses` and changed lanes are rebuilt. |
| D7 | **Sync only what changed.** `RailView::sync` recomputes `focus_target()` only when the selection, current project, the selected lane's group or the daemon changed, and `board_inputs()` only when worktrees, sessions or the project changed **and** a board listener is attached (the shell registers one; the bare rail has none). Both keep their existing equality guards, so emitted events are identical. |
| D8 | **The shell hears only real pane changes.** `TerminalPane::refresh` returns whether anything changed and the shell notifies only then. (A return value on `refresh`, not a change to the feed.) |
| D9 | **Startup phases first.** The startup report gains `startup.phases` (info, never gated): process start → `main`, after `gpui_kit::init`, after fonts, after theme, after backend, window opened, first render, loaded, first frame, each as process age from the same clock as `first_frame_ms`. Then, guided by those numbers: drop the second `Theme::change` (set the mode once); build `BoardView` on first switch to the board (focus view never pays for it); run `cleanup_clip_dir` on the background executor; ship the brand mark at the size it is drawn (2× its 22 px box) so the decode is ~4 KB, not 815 KB; anything else the phases show over ~10 ms is moved after the first frame where it is not needed for it. The board's first-frame stamp is aligned with the rail's ("two frames after loaded") so the numbers compare, recorded as a deliberate re-baseline. |
| D10 | **Every-surface memory.** A new suite `all-surfaces` (`--startup-perf --view focus --scenario large --all-surfaces`): after load it opens the board, returns to focus, raises a toast and opens a menu, settles 1.5 s and samples `memory_all_surfaces.private_working_set_mib`, gated with the 60 MiB budget. Trims: D9's lazy board and small brand mark. If the measured value is far under budget, no further trimming is done for its own sake. |
| D11 | **Harness changes** (`gpui/perf/src/suites.rs`, app reports): `live.group_renders_per_s` stops being two-sided (`steady`) and becomes lower-is-better, because pulses no longer render groups; a new report field `pulses.sprites` (animated sprites painted, counted at paint) gets a suite check `AtLeast 1` on the motion-on live suites, so broken pulses still break the run. New suite `rail-idle-pulsing` (no ticks, motion on, 10 s): gated `live.cpu_percent_of_one_core`, which measures what the scene pulses cost. New `all-surfaces` (D10). Re-baselining is done once at the end, `--update-baselines --runs 10`, only for suites whose numbers moved because of this work or that are new, each explained in `perf.md`. |
| D12 | **Rail drift verdict** is written in `perf.md` from the archaeology plus a same-session A/B: today's tree with and without D5–D7 on `rail-live-large` and `rail-drag`. The historical rows stay in `baselines.json` as `historical` (never gated). |
| D13 | **Tests** (`/tdd`, `#[cfg(test)]` in the same commit): pulses — a group with pulses renders once and not again over 5 s of virtual time with motion on (today it renders ~75 times); each pulsing element exposes its sprite ids under motion and its static ids under reduced motion; the timed transformation's period/alternate/range per pulse kind (pure helper in `motion`). Store — a daemon-only batch leaves every group's `Arc` and props untouched and notifies only the dock; `set_props` with one changed lane rebuilds one `LaneLabels`; `board_inputs`/`focus_target` not rebuilt on an unrelated update and identical events when they are. Shell — an unchanged refresh doesn't notify the shell. Startup — phases are monotonic and present in the report. Vendored crate — the demand/linger/park decision is a pure function (`VsyncDemand`) with unit tests inside the vendored crate (run by `cargo test -p gpui-pre-windows` on Windows; not part of the workspace test run, recorded). |

## Architecture

```
gpui/vendor/gpui-pre-windows/      patched copy (frame_waker, schedule_frame, demand-driven vsync)
perf/gpui-patches/                 0001-*.patch, README.md, apply.ps1
Cargo.toml                         [patch.crates-io] gpui-pre-windows → vendored path
gpui/app
  motion.rs        pulse TimedTransformation helpers; driver/levels removed
  group.rs         pulses as SVG sprite stacks; incremental Cache; no animation wrapper
  assets/pulse/    dot, dot-glow, ring, ring-glow, block, block-glow SVGs
  rail.rs          RailDock cached view; sync gating; board-listener flag
  store.rs         daemon-only fast path; focus/board inputs on change only
  focus/mod.rs     lazy BoardView; notify on real pane change
  focus/pane.rs    spinner as a scene rotation; refresh returns changed
  focus/topbar.rs  right-sized brand mark
  main.rs          single theme build; deferred clip cleanup; startup phase stamps
  live_perf.rs / board_perf.rs   phases, pulses.sprites, all-surfaces, aligned board stamp
gpui/perf/src/suites.rs   rail-idle-pulsing, all-surfaces, group renders one-sided, checks
```

## Dependencies

- #88 harness (landed), #90 toasts (landed; the toast layer stays in the shell and rail).
- GPUI pinned at `gpui-kit =0.11.0` / `gpui-pre =0.3.14`; the vendored crate must match that
  version exactly or `[patch]` is ignored with a warning.

## Coordination (task #86)

- No change to `TerminalPane::feed`, `gpui/terminal/src/scroll_seam.rs`, the line cache or the
  terminal element's paint, or `present.rs`'s eager-present hook contract.
- **Frame scheduling changes underneath every pane** (D4): the window gets frames only on demand
  instead of on every vblank. GPUI already re-arms frames on demand (dirty views, next-frame
  callbacks, scene animations, throttled retries), which is what macOS and Linux rely on; the eager
  present calls `RedrawWindow` itself and is unaffected. The typing suite (`focus-typing-mock`) is
  the guard; the #86 worktree should re-run its latency harness after rebasing over this.
- `TerminalPane::refresh` gains a `bool` return (D8); the pane's spinner overlay moves to a scene
  rotation (D3). Both are outside the feed.

## Risks

1. **A missed re-arm in D4** would freeze the window until the next input (a frame that GPUI only
   requests on the next vblank). Mitigated by the 250 ms linger, by GPUI's own `schedule_frame` +
   `wake_platform` calls, by the kill switch, and checked by every perf suite (all of them depend
   on frames arriving: drag, typing, smoke, live ticks) plus a manual run of the plain app.
2. **SVG glow fidelity.** resvg must rasterise `feGaussianBlur` into the alpha mask GPUI uses; if it
   doesn't, the glow sprite is a pre-blurred radial gradient instead. Checked by screenshot early.
   A fixed-size glow that fades in instead of growing is a small, recorded departure from CSS.
3. **Sprite clipping.** A sprite is clipped by the content mask at paint; the glow must sit inside
   the group card's and the list's masks as the box-shadow does today. Checked by screenshot.
4. **Headless tests can't see scene animation** (no frame loop in tests). Tests assert render
   counts and element ids; the sprites' motion is checked live by `pulses.sprites` and a visual run.
5. **Startup may have a floor above 300 ms** (process start, DLL loading, DirectX device and
   swapchain creation, DirectWrite font registration). If the phases show the floor is in GPUI or
   the OS, it is reported with the measured numbers rather than gamed.
6. **Session noise exceeds the gate** (seen in this session's before-run). Final verification
   re-baselines only changed/new suites with 10 runs, then runs the full `--runs 3` gate in the
   same session.

## Open questions (settled with the recommendation)

1. *Overlay layer for pulses (one view painting every pulse at recorded positions) instead of SVG
   sprites?* No: it couples to layout and scrolling and still re-renders the root at 15 fps; scene
   animation needs no re-render at all and is upstream GPUI.
2. *Patch GPUI via a fork or a git dependency?* No: ADR-0003, a vendored patch set.
3. *Gate the vsync change behind an opt-in flag?* No: it is the point of the budget; default on,
   with an opt-out kill switch (ADR-0003's "switched by a flag").
4. *Port the board's ready pulse to sprites?* No: it is an opacity over a row of cards, transient.
5. *Drop fonts (Inter faces) to save startup/memory?* Only if the phases show font registration is
   a large share; they are needed for parity, so first try registering only what the first frame
   uses, then the rest after it.

## Revisions after the refine pass (binding; these replace D1–D13 where they conflict)

One read-only review (a fact check against trunk and the GPUI registry sources, plus an adversarial
pass) confirmed: scene animation is public through `gpui_kit` (`gpui-kit lib.rs:101` →
`elements/mod.rs:25`), sprites are monochrome alpha masks tinted by `text_color`
(`window.rs:5519`, `svg_renderer.rs:289-311`), a sprite fading **from** alpha 0 works (inserted at
alpha 1, the pose alpha applied before each present, `svg.rs:170-175`, `scene.rs:123`), cached
replay rebuilds the animation (`scene.rs:286-295`), and resvg 0.46 renders `feGaussianBlur`
unconditionally (`resvg src/filter/mod.rs:399`). A `/prototype` of D4 ran alongside this pass
(`prototype/demand-vsync`, `eaf8bd5`): `rail-idle-reduced` **2.34% → 0.16%**, with
`focus-typing-mock`, `focus-smoke-mock` and `rail-drag` unchanged. It changed the following:

- **V1. Pulse easing is "visually equivalent", not exact.** GPUI's `Easing::EaseInOut` is
  quadratic (`animation.rs:500`); `motion::ease_in_out` is CSS `cubic-bezier(.42,0,.58,1)`. They
  differ by at most about 0.012 of the level (under 1% opacity). The helper's test compares with
  that tolerance.
- **V2. D4's frame sources, completed.** Besides `frame_waker`/`schedule_frame`, the patch requests
  a frame from every Windows path that relied on the next vblank:
  - **Presents keep the loop alive (the macOS rule, `display_link.rs:300-356`):** each
    `WindowsWindow::draw` (a present) requests one more frame, so GPUI's 1 s keep-presenting
    after high-rate input (`window.rs:1406-1414`) and `needs_present` keep getting `WM_PAINT`s; a
    `WM_PAINT` that presents nothing ends the chain. The 250 ms linger stays only as a backstop.
  - **Re-entrant draws:** `draw_window`'s deferral branch (`events.rs:1361-1373`, which
    `ValidateRect`s and says it relies on the vsync re-invalidate) requests a frame.
  - **Touchpad scrolling (DirectManipulation in `MANUALUPDATE` mode, updated only inside
    `draw_window`):** the DM pointer hit-test, every `OnViewportStatusChanged` to a non-`READY`
    status and every `OnContentUpdated` request a frame, so a gesture and its inertia keep
    getting updates and stop when the viewport returns to `READY`.
  - **Hidden or minimized windows** neither consume their demand nor keep the thread awake; the
    OS's `WM_PAINT` on restore draws them.
  - **The first frame after a park is immediate:** a thread woken from its park invalidates at
    once instead of waiting a vblank (`DwmFlush` returns early after idle and the fallback sleeps a
    full interval, `vsync.rs:41-57`).
  - `present.rs` (the eager present, #86's) uses `InvalidateRect` (`present.rs:241-256`), not
    `RedrawWindow`; an OS invalidation is unaffected either way. Its module doc describes the
    every-vblank behaviour this removes; that is noted for #86, not edited here.
- **V3. Pulses still run the frame callback at the display rate.** GPUI's frame pacer calls
  `schedule_frame` + `wake_platform` on every deferral (`window.rs:2004-2022`), so with an animated
  sprite on screen the window gets a `WM_PAINT` every vblank and presents at the sprite cap
  (15/s). Pulses then cost the old idle floor plus 15 presents/s, instead of the floor plus 15
  group-and-root renders/s. Fixing the pacer means patching `gpui-pre` itself: out of scope,
  recorded as owed. `rail-idle-pulsing`'s CPU is therefore **info**, not gated, and its report
  carries the refresh interval.
- **V4. Patch identity and live proof.** The patched platform implements
  `Platform::debug_state` with `keitora_patches` (`["0001-demand-driven-vsync"]`), the vsync mode
  (`demand` / `always`) and running counts of `WM_PAINT`s and presents. Every perf report records
  the patch list and mode under `env` (read through `App::debug_state`), and the harness checks
  `env.vsync == "demand"` on every mock suite, so a stale build or the kill switch can't silently
  measure upstream. The live suites report `live.presents_per_s` and `live.paints_per_s` (info).
  `pulses.sprites` (D11) is replaced by this: on `rail-idle-pulsing` the checks are
  `live.presents_per_s >= 10` and `live.group_renders_per_s <= 1`, which prove the pulses animate
  in the scene and not by re-rendering.
- **V5. The vendored crate is excluded from the workspace** (`exclude` in the root `Cargo.toml`),
  so workspace clippy and tests never lint 13k lines of upstream code; `cargo fmt --all --check`
  formats it with its own manifest's edition and passes unchanged (checked). lint-staged's rustfmt
  step skips `gpui/vendor/` (`scripts/rustfmt-staged.mjs`; it forces `--edition 2021`). Files are
  LF per `.gitattributes`; `apply.ps1 -Check` compares ignoring CR. The vendored unit tests run once
  with `cargo test --manifest-path gpui/vendor/gpui-pre-windows/Cargo.toml -j 4` (its own lock and
  target dir), recorded in `perf.md`; they are not part of the workspace run.
- **V6. Pulse sprites, authored correctly.** Glow SVGs use `filterUnits="userSpaceOnUse"`, a
  viewBox padded by at least 3σ, σ = blur / 2; the sprite element is laid out absolutely at the
  padded size so its box covers the glow (its clip and draw order). The comparison target is
  today's `BoxShadow` rendering (screenshots before and after), not CSS. **The status block has no
  fixed height** (it stretches with the lane, `group.rs:1047, 1162-1168`): its shape and glow SVGs
  are generated per `(w, h)` and served by `AppAssets` under a dimensioned path
  (`keitora/pulse/block-14x{h}.svg` and its glow), so GPUI's atlas caches them by path and size.
  Dots and the ring are fixed-size static assets. A screenshot gate in the first pulse commit
  decides between `feGaussianBlur` and a radial gradient.
- **V7. Headless pulse tests** assert render counts (one render over 5 s of virtual time with motion
  on), element ids (sprites under motion, static elements under reduced motion), and, through
  `painted_quads()` (test-support, `window.rs:3272`), that the static glow quads are gone while
  pulsing. Sprite poses are not observable headless; the live check is V4.
- **V8. D8 is dropped.** There is no `TerminalPane::refresh`; the notify at `focus/mod.rs:623` is in
  `FocusShell::refresh`, which only runs on `RailEvent::Focus`, already change-gated
  (`rail.rs:447-451`). Nothing in the pane's API changes.
- **V9. D5 is reshaped.** `SessionsChanged` and `DaemonStats` arrive in the same mock tick
  (`mock.rs:936-951`), so a daemon-only batch may never happen in the suites. Instead `recompute`
  rebuilds groups only when a slot the groups read changed (or `labels_until` expired,
  `store.rs:807-810`), and always rebuilds the dock; the dock is its own cached `RailDock` view, so
  a dock change never re-renders the rail root. Which slots feed groups is read from `build_input`
  and `props_for`, and a test pins the classification.
- **V10. D6 and D7 only as far as the numbers show.** D7's board-listener gate helps only the bare
  rail (the shell always listens), so it becomes change-gating alone: `board_inputs()` and
  `focus_target()` are rebuilt only when their source slots changed, for everyone, and `perf.md`
  says honestly what that saves in focus view. D6's lane-label reuse must key on the hint badges
  too (`group.rs:281-292`) and is built only if a profile of the tick shows `Cache::new` is a
  material share of apply.
- **V11. Honest harness changes.** Definition changes land **first**, before any optimisation,
  each seeded on the unoptimised tree in its own commit: the board's first-frame stamp aligned with
  the rail's, `group_renders_per_s` one-sided, the `env.vsync` check, and the new suites
  (`rail-idle-pulsing`, `all-surfaces`). Gains are then shown by an **interleaved A/B of the
  before and after binaries in one session** (`perf.md`), and only metrics the harness reports as
  `improved` are locked in at the end with `--update-baselines --runs 10 --only <suites>`, each
  explained. P8 budgets are displayed, never enforced (`suites.rs:59-61`): D10's suite is gated by
  the 10% rule, and the budget verdict is reported separately.
- **V12. Startup stamps bracket the platform.** `startup.phases` adds stamps before and after
  `gpui_kit::application()` (D3D device, DirectComposition and DirectWrite creation happen there),
  so the floor is attributed. A lazy `BoardView` moves the 200-task load to the first board switch;
  that switch is measured (`board.first_show_ms`, info) so the cost is moved, not hidden. A
  realistic floor is about 200–300 ms; the measured number is reported, not promised.
- **V13. Ids under the cards change once** when the `with_animation` wrapper goes
  (`group.rs:453-455`); tests that build those ids are updated in the same commit.
  `focus/element.rs:302`'s `request_animation_frame` (#86's area) still wakes the window under D4
  (`on_next_frame` calls `schedule_frame` and `wake_platform`, `window.rs:3075-3081`).
