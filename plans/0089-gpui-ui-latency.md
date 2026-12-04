# 0089 — GPUI UI keystroke latency: measure and cut "frame read → painted"

Task #89 (Phase P of `plans/gpui-poc-completion.md`). Branch
`llm/andrew/keitora/0089-gpui-ui-latency`, off the local trunk `gpui-poc`. Local only.

## Goal

The UI hop of a keystroke, `frame_read_to_painted` (the echo Frame read off the source
→ the paint stamp), is about 6.4 ms p50 / 8.7 ms p95 on the mock source at 240 Hz
(`gpui/results/baselines.json`, `focus-typing-mock`). P8's budget is under 3 ms p50 at
240 Hz, or a report of the measured floor. Measure the hop phase by phase, find where it
goes, cut it, and lock the win in the harness.

## What the code does today (read from the sources)

- **Frames are clocked by a vsync thread.** `gpui-pre-windows` 0.3.14 `platform.rs`
  `begin_vsync_thread`: a `VSyncProvider` thread blocks in `DwmFlush()` (`vsync.rs`),
  then `RedrawWindow(hwnd, RDW_INVALIDATE)` for every window. The `WM_PAINT` that
  follows runs `draw_window` (`events.rs`) → GPUI's `on_request_frame` callback
  (`gpui-pre` `window.rs` ~1908). On Windows `frame_waker` and `schedule_frame` are
  no-ops, so **nothing but `WM_PAINT` ever draws a window**: a notify only marks it
  dirty and waits for the next vsync tick.
- **One request-frame callback does, in order:** run the pending `on_next_frame`
  callbacks, then (if dirty) `window.draw` + `window.present` inside one
  `handle.update`. `present` → `DirectXRenderer::draw` → `Present(0, 0)` on a
  `DXGI_SWAP_EFFECT_FLIP_SEQUENTIAL` swap chain made for DirectComposition
  (`CreateSwapChainForComposition`, `directx_renderer.rs` ~1348). Sync interval 0: it
  does not block on vblank; DWM picks the buffer up at its next composition.
- **The paint stamp is the next tick.** `TerminalElement::paint` (`gpui/app/src/focus/
  element.rs`) registers `window.on_next_frame(...)` when a probe asks; that runs at the
  start of the next request-frame, i.e. the next vsync tick after the draw. So
  "painted" means "the DWM pass after our Present has run".

So, before any profiling, the arithmetic is: an echo Frame arrives at a uniformly random
point of a 4.17 ms interval, waits on average **½ interval** for the tick that draws it,
and is stamped **one full interval** after that tick: ≈ 1.5 × 4.17 = 6.25 ms, plus the
CPU work. That is the measured 6.4 ms. The hop is dominated by frame-clock
quantisation, not by CPU work. Step 1 confirms (or refutes) this with stamps.

## Scope

**In:**
1. A **frame trace** (perf feature only): QPC (`Instant`) stamps of each echo through
   the UI: frame read (source thread) → pump wake → model applied (notify) → pane
   render → element prepaint start/end (with line-cache hits/misses) → paint end →
   **after Present returned** (a `cx.defer` from paint: deferred effects flush when the
   draw's outer `update` ends, which is after `window.present()`) → the paint stamp
   (next tick). Plus the DWM clock (`DwmGetCompositionTimingInfo`, `qpcVBlank` +
   `qpcRefreshPeriod`) to place Present against the vblank grid (which DWM pass can pick
   the buffer up). Emitted as extra hops `ui.*` in the typing report, so the harness and
   the JSON carry the breakdown (p50/p95) with no new reporting code.
2. **Root cause** from the trace: vsync wait vs CPU vs Present/GPU.
3. **Experiments**, each measured with the harness + the trace, kept only if they win
   with no visual regression:
   - **E1 eager draw** (the expected main win): when a shown pane's output changes,
     ask Windows for a `WM_PAINT` now (`InvalidateRect` on the window's `HWND`, async:
     the paint is synthesised once the message queue is empty) instead of waiting for
     the next vsync tick. GPUI's own request-frame path then draws and presents the
     dirty window. App-side, no GPUI patch. Rate-limited to one kick per refresh
     interval so a flood of output doesn't draw at the output's rate. A CLI switch
     turns it off for A/B runs.
   - **E2 DXGI max frame latency 1 + waitable object**, **E3 tearing present**: GPUI
     patches. Evaluated against the trace: if Present returns in well under a frame and
     the buffer is always picked up by the next DWM pass, there is no queue to shorten
     (E2), and a DirectComposition swap chain cannot tear (E3, the HWND swap chain path
     would be needed, and tearing is only seen with independent flip). Prototyped on a
     throwaway `prototype/<name>` branch only if the trace shows queueing.
   - **E4 damage-only row repaint / layout skip**: evaluated against the trace's CPU
     phases. If render + prepaint + paint is a small fraction of the hop, not worth
     the risk to #86's element.
4. **Report**: before/after breakdown table, verdicts; harness baselines updated only
   for `focus-typing-mock` metrics intentionally improved.
5. If feasible, one guarded `--terminals isolated-patched` typing run end-to-end.

**Out:** the pane's feed/model/scroll/selection (#86 owns them and will swap the feed to
a byte stream); non-Windows platforms (the eager kick is Windows-only; other platforms
keep GPUI's scheduling); any change to herdr.

## Technical design

### Frame trace (`gpui/app/src/focus/frame_trace.rs`, `perf` + tests)
- A pure `FrameTrace` model: per draw (keyed by the model version painted) the stamps
  `render`, `prepaint_start`, `prepaint_end`, `paint_end`, `presented`, `line_hits`,
  `line_misses`, and the vblank grid sample; per key the typing run's own `echo_frame`,
  `applied`, `painted`. `hops(records)` joins each echoed key to the first draw whose
  version ≥ the key's `applied_version` and emits samples (ms):
  `ui.read_to_wake`, `ui.wake_to_applied`, `ui.applied_to_render` (the wait for a
  frame), `ui.render_to_prepaint_end` (layout + shaping), `ui.prepaint_end_to_paint_end`,
  `ui.paint_end_to_presented` (rest of draw, GPU submit, Present),
  `ui.presented_to_painted` (wait for the next tick), `ui.presented_to_vblank` (DWM
  pickup), `ui.read_to_vblank` (frame read → the vblank whose DWM pass composes it: the
  on-glass estimate, scan-out starts one refresh later), `ui.line_misses`.
- Hooks: the probe already observes `frame_read`/`model_applied`/`painted`. New optional
  `PaneObserver` hooks (default no-op, so #86's observers are unaffected):
  `pump_woke`, `drawn(DrawStamps)`. The element fills `DrawStamps` (it already owns
  `stamp`), only when a probe stamps paints. The pump-wake stamp is one line at the top
  of `on_events`. No change to `feed`.
- The DWM sample is Windows-only (`windows-sys` `Win32_Graphics_Dwm`); elsewhere `None`.

### Eager draw (`gpui/app/src/present.rs`)
- `EagerPresent { hwnd, last_kick: Cell<Option<Instant>>, min_gap }` with a pure policy
  `should_kick(now, last_kick, min_gap) -> bool` (tested). `min_gap` = the window's
  refresh interval (`crate::perf::refresh_interval`-like read of `window.refresh_interval`,
  clamped).
- Wiring: `FocusShell` takes the `HWND` from `window.window_handle()` (raw-window-handle
  `Win32`) when it is built, and observes each pane it makes (`cx.observe(&pane, ..)`):
  when the **visible** pane notifies, kick. Observing the entity keeps every change
  inside the shell; the pane is not touched.
- `--present vsync|eager` (default eager; `vsync` = today's behaviour) for A/B; the
  typing report's `env` records the mode.
- Safety: `InvalidateRect` only marks the client area; GPUI's draw path is unchanged
  (the re-entrancy guard, device-loss handling and throttling all still apply). A kick
  while nothing is dirty costs one no-op request-frame (it does run pending
  next-frame callbacks early, which only makes animations no later).

### Harness
- `focus-typing-mock` keeps its gated metrics; the `ui.*` breakdown hops are added as
  `info` metrics (p50 of the main phases), so every harness run shows the breakdown.
- Baselines for `frame_read_to_painted.p50/p95` and `t0_to_painted.p50` re-seeded
  (`--update-baselines --only focus-typing-mock --runs 10`) only if E1 is kept.

## Dependencies
- #88's harness (merged on the trunk). `windows-sys` gains `Win32_Graphics_Dwm` and
  `Win32_Graphics_Gdi`; `raw-window-handle` (already in GPUI's tree) for the HWND.
- Coordination with #86: one new line at the top of `on_events`, two default-no-op
  observer hooks, and stamp code in `TerminalElement::prepaint/paint` behind the
  existing `stamp`. Noted in `gpui/FRICTION.md`.

## Risks
- **Stamp semantics shift.** With eager draw, the next-frame stamp still means "the
  DWM pass after Present has run" (the next tick follows the eager draw), so before and
  after compare like with like. The vblank-grid hop (`ui.read_to_vblank`) is the
  independent cross-check: if eager draws Present too close to vblank to be picked up,
  it shows there.
- **Extra draws under output floods**: bounded by the kick rate limit (≤ one extra draw
  per refresh interval); checked with `focus-live-large`/`rail-live-large` CPU in the
  full harness run.
- **WM_PAINT starvation**: Windows synthesises `WM_PAINT` only when the queue is empty;
  GPUI's foreground loop processes paint after 10 ms of tasks. The trace's
  `applied_to_render` shows whether the kick lands.
- **PresentMon** needs ETW rights (admin); used only if it runs unelevated from an
  existing install, otherwise DWM timing info stands in.

## Open questions (self-decided under auto-advance)
- Eager default on? Yes if it wins with no regression in the full mock harness;
  `--present vsync` keeps the old behaviour reachable.
- Does any of E2/E3/E4 earn a GPUI patch set? Decided by the trace (see Scope 3).

## Complexity
Medium (≈6–8 files, two subsystems: the app's focus view and the harness). Fracture,
Singletonize and Loss check skipped; one review subagent folded in as Revisions.

## Revisions (binding; from the review against the code)

1. **Arithmetic.** CPU time does not add to the 1.5-interval estimate: the stamp is the
   tick after the draw tick however long the draw took (under one interval). Expected
   before: p50 ≈ 1.5 × 4.17 = 6.25 ms, p95 ≈ 1.95 × 4.17 = 8.1 ms; CPU only shows as
   missed ticks. With eager draw: p50 ≈ ½ interval + wake + draw ≈ 2.1–2.6 ms.
2. **Other draw paths exist.** `WM_PAINT` (and `WM_GPUI_FORCE_UPDATE_WINDOW` after device
   loss) are the only paths that *present*; key dispatch and touch may draw early without
   presenting (`gpui-pre` `window.rs` ~6537). The typing probe types from a task
   (`send_text`), so it never hits that path.
3. **Hop names use `_`, not `.`** — the harness splits metric paths on every `.`
   (`gpui/perf/src/path.rs`). The trace emits `ui_read_to_wake`, `ui_wake_to_applied`,
   … `ui_read_to_vblank`, `ui_line_misses` (a count). Harness `info` metrics read these.
4. **Kick on output frames only, not on every notify.** Typing itself notifies
   (`send_text` → `input_sent` → `changed`); a keystroke kick would use up the
   rate-limit slot just before its echo. The pane gets one optional, non-perf hook
   (`set_on_output`) fired at the end of `on_events` when a Frame was applied while
   the pane is visible; the shell installs the kicker there. The pump/feed logic is
   untouched (one call after the batch).
5. **Eager wiring is not perf-gated** (`pane_observers` are `cfg(test|perf)`); only the
   frame trace is perf/probe-only.
6. **The gated stamp can flatter eager draw.** The next-frame stamp fires at the next
   tick; an eager `Present` landing just before a tick but after DWM began its pass would
   be stamped one refresh early, and any extra `WM_PAINT` runs pending stamps early.
   **E1 is kept only if `ui_read_to_vblank` (frame read → first vblank after Present
   returned, from DWM's clock) improves by about the same amount** as the stamp.
7. **Clock pairing.** DWM's `qpcVBlank` is mapped to `Instant` through a paired
   `QueryPerformanceCounter` sample taken right after the `Instant` stamp
   (`to_next_vblank`); `Instant` is QPC-based on Windows, so the pairing error is the
   gap between the two reads (sub-µs).
8. **`raw-window-handle = "0.6"`** is a direct `cfg(windows)` dependency (not re-exported
   by gpui-kit). The HWND is taken per `FocusShell` (there are two `open_window` sites).
9. **E2/E3 without a patch first.** GPUI already has an HWND-bound swap chain behind
   `GPUI_DISABLE_DIRECT_COMPOSITION` (`gpui-pre-windows` `platform.rs` ~251,
   `directx_renderer.rs` ~1370). Measure that path with the trace; only if it shows
   queueing or a pickup gain is a patch set (max frame latency 1 + waitable, tearing)
   prototyped on `prototype/<name>`.
10. **Throttles stay.** Low-power mode still throttles to ~33 ms (`platform.rs` ~2897)
    and inactive windows to 30 fps where enabled; a kick under a throttle is deferred by
    GPUI's `FramePacer`, which is the intended behaviour.
11. **#86 note** goes in `gpui/FRICTION.md` against the actual diff: the wake stamp and
    output hook in `on_events`, two default-no-op observer hooks, `rendered_at` in
    `render`, and the stamp-gated prepaint/paint trace in `TerminalElement`.
