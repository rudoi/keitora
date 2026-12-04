# 0089 results: the keystroke UI hop, phase by phase

Machine: 32 logical CPUs, 240 Hz display (4.17 ms), Windows 11, release build with the
`perf` feature. Mock source, `--perf typing --terminals mock --keys 300 --runs 1`; five
runs of each mode interleaved, medians of each run's p50/p95. Every hop is in ms.

## Breakdown (`ui_*` hops from the frame trace)

| Hop | vsync p50 | vsync p95 | eager p50 | eager p95 |
|---|---|---|---|---|
| read → pump wake (channel) | 0.010 | 0.017 | 0.010 | 0.017 |
| wake → model applied (feed + notify) | 0.044 | 0.065 | 0.045 | 0.066 |
| **applied → render (waiting for a frame)** | **2.439** | **4.799** | **0.549** | **0.881** |
| render → element prepaint (layout) | 0.123 | 0.170 | 0.127 | 0.189 |
| prepaint (row shaping; 1 row shaped per key) | 0.156 | 0.213 | 0.160 | 0.220 |
| prepaint end → paint end | 0.319 | 0.460 | 0.336 | 0.470 |
| paint end → `Present` returned (scene, GPU submit, Present) | 0.237 | 0.323 | 0.246 | 0.346 |
| render → `Present` returned (all draw CPU) | 0.843 | 1.100 | 0.877 | 1.140 |
| **read → `Present` returned** | **3.370** | **5.698** | **1.505** | **2.109** |
| `Present` → paint stamp (next vsync tick) | 2.917 | 4.267 | 0.732 | 3.347 |
| `Present` → DWM's target vblank | 5.820 | 6.550 | 6.051 | 7.959 |
| **frame_read_to_painted (gated stamp)** | **6.288** | **8.654** | **2.370** | **4.712** |
| read → next vblank after `Present` (lower bound) | 5.049 | 7.300 | 3.558 | 5.460 |
| **read → DWM's target vblank (on-glass estimate)** | **9.190** | **11.425** | **7.604** | **9.481** |

## Root cause

- The CPU work is ~0.85 ms per key (one row shaped; the line cache hits the rest).
  Channel, wake and feed are ~0.06 ms together.
- Before: **2.4 ms p50 / 4.8 ms p95 is waiting for a frame.** GPUI on Windows draws only
  on `WM_PAINT`, which a vsync thread posts once per refresh after `DwmFlush` returns.
  A notify only marks the window dirty. The stamp is the tick after the draw tick, so
  the gated hop was ≈ 1.5 refresh intervals no matter how fast the draw is.
- After `Present`, DWM's composition pipeline displays the frame at the vblank it
  announces (`qpcVBlank`), about 6 ms (1.4 intervals) later in both modes. The app
  doesn't control this: it is the floor of a composed (DirectComposition, "Composed:
  Flip" in PresentMon) window.

## Experiments

| Experiment | Verdict |
|---|---|
| E1 eager draw: `InvalidateRect` on output, one kick per refresh | **Kept.** read → Present 3.37 → 1.51 ms p50 (5.70 → 2.11 p95). The on-glass estimate drops 1.59 ms p50 / 1.94 ms p95. The gated stamp drops 3.9 ms; it **overstates** the gain (Revision 6), because the next tick now follows Present by 0.7 ms and no longer adds a whole interval. The stamp now means "DWM ran a pass after Present". The on-glass gain is the ~1.6–1.9 ms the trace shows. |
| E2/E3 HWND swap chain (`GPUI_DISABLE_DIRECT_COMPOSITION=1`, no patch) | **No gain; not adopted.** Three interleaved runs of each: eager on the HWND swap chain gave read → Present 1.50 ms, Present → DWM target 6.06 ms and on-glass estimate 7.69 ms p50. The DirectComposition swap chain gave 1.49 / 5.97 / 7.49. vsync on HWND gave 9.28, the same as on DirectComposition. A windowed HWND flip chain is still composed by DWM, so the swap-chain kind doesn't move the floor. |
| E2 max frame latency 1 + waitable | **Not prototyped.** Present returns in ~0.25 ms after paint and never blocks, and a key frame is never queued behind another (one draw per key). There is no queue for a latency-1 swap chain to shorten. |
| E3 tearing present | **Not prototyped.** A DirectComposition swap chain can't tear. Tearing needs the HWND swap chain plus independent flip, and E2/E3's HWND run shows what that path gives. Behaviour-changing for little gain on a composed window. |
| E4 damage-only row repaint / layout skip | **Rejected.** All draw CPU is 0.85 ms. Damage-only paint could save part of 0.34 ms (paint), and a layout skip ≤ 0.13 ms. That would change #86's element for ≤ 0.4 ms. |
| PresentMon on-glass | The AMD-bundled PresentMon runs unelevated ("Composed: Flip", sync interval 0, no tearing), but `DisplayLatency` is `NA` without elevation. DWM's `qpcVBlank` stands in (the on-glass estimate above). |

## Harness (`pwsh scripts/gpui-perf.ps1`, 5 runs; baselines re-seeded with 10)

- `focus-typing-mock`: `frame_read_to_painted` p50 6.39 → 2.52 ms, p95 8.69 → 5.67;
  `t0_to_painted` p50 6.58 → 2.63. The `ui_*` info rows are seeded too, so a later
  change to the breakdown shows up.
- Full mock run: every other suite ok or improved, except `rail-live-large`
  `tick_cost.draw.p50` (0.685 → ~0.79 ms). The rail view has no terminal pane, so neither
  the kick nor the trace runs there. The **pre-change tree** (`f642dc4`) reproduced it at
  0.784 ms on the same machine, the same day. That is the rail drift already pointed at
  the render-budget task, not this change, and its baseline was left alone.

## Review fixes (paced kicks, honest gate)

Eager stays the default on Windows. The kick is now paced by the pane's actual draws
with the display's real interval (updated on display changes, 60 Hz fallback) plus one
trailing kick, skips a minimized/hidden window, and never touches a closed window's
HWND. Off Windows the default is vsync. The frame trace is test/perf-only, and DWM's
clock is read once per new version.

- **Gate:** the typing suite now gates `ui_read_to_presented` p50 (budget 3 ms) and
  checks `env.present` (`eager` on Windows); `frame_read_to_painted` and
  `t0_to_painted` are info, since the paint stamp flatters an eager draw. Baseline
  entries carry `"present": "eager"`.
- **Re-baseline** (10 runs, clean commit `0196f9a`, eager), against the earlier eager
  seed (`138ca3f`, uncommitted tree):

| Hop (ms) | before p50 | before p95 | after p50 | after p95 |
|---|---|---|---|---|
| read → `Present` returned (gated) | 1.505 | 2.109 | **1.527** | **2.089** |
| read → DWM's target vblank (on-glass estimate) | 7.556 | 9.462 | **7.657** | **9.592** |
| read → next vblank (lower bound) | 3.657 | – | 3.592 | – |
| frame_read_to_painted (stamp, info) | 2.520 | 5.669 | 2.395 | 4.835 |

  "Before" read → `Present` is the five interleaved eager runs of the breakdown above
  (that seed didn't record it); the other rows are the old seed. All within noise:
  pacing by draws doesn't slow a lone keystroke (its first output kicks at once). For
  reference, vsync drawing measured 3.37 ms read → `Present` and 9.19 ms on-glass p50.

## End to end on patched herdr (`--live isolated-patched`, one run of 3 × 500 keys)

Private patched server, teardown clean (private panes left 0, live panes and identity
unchanged), eager present: **keystroke → painted 3.49 ms p50 / 6.00 p95**, frame read →
painted 2.40 / 4.81, stdin → echo frame 0.93, read → Present 1.46 / 2.10. DWM's target
was never ahead of now in this run, so `ui_read_to_target` fell back to the next vblank
(3.57 / 5.48): a lower bound there, not the composed-pipeline estimate.

## Kept

- Eager present (default on Windows; `--present vsync` for A/B; vsync elsewhere). No
  GPUI patch set was needed: `perf/gpui-patches/` is not created, and ADR 0003 stands
  for when one is.
- The frame trace (`ui_*` hops) in every typing report (perf builds), with read →
  `Present` as the gated hop and the rest as harness `info` rows.
