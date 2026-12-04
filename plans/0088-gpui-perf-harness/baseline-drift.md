# Baseline drift: trunk against the earlier recordings

`gpui/results/baselines.json` was seeded from one full harness run on trunk at `5396b67`
(1 warm-up and 5 runs per suite, round-robin; the board later re-seeded with 10 runs; release build, 32 logical CPUs, 240 Hz,
mock backend). Where an earlier committed recording measured the same thing, it is kept
in the entry as `historical`, with `historical_source`. The gate never reads it.

These are the metrics where trunk is more than 10% away from its historical value.
**The harness does not decide whether any of them is a real loss.** Several of the
recordings were taken under different conditions:
- `perf-rail.json`'s live runs used an older `large` scenario (96 lanes, not today's
  100) and 20 s windows, one run each.
- The drag figures are the midpoints of two runs reported in `FRICTION.md`.
- The earlier runs had GPUI's inactive-window throttle on whenever their window lost
  focus. The harness turns it off.

They're listed for the user to judge, worst first.

| Suite | Metric | Historical | Trunk | Δ |
|---|---|---|---|---|
| `rail-live-large` | `tick_cost.apply.p50_ms` | 0.14 | 0.23 | +64.3% |
| `rail-drag` | `draw.p95_ms` (info) | 1.315 | 1.868 | +42.1% |
| `rail-live-large` | `tick_cost.draw.p95_ms` (info) | 6.107 | 8.53 | +39.7% |
| `board` | `drag.per_move.draw.p50_ms` | 9.699 | 12.669 | +30.6% |
| `board` | `dispatch_menu.open_and_draw.p50_ms` | 10.443 | 13.474 | +29.0% |
| `rail-live-large` | `tick_cost.draw.p50_ms` | 0.545 | 0.685 | +25.7% |
| `rail-idle-reduced` | `live.cpu_percent_of_one_core` | 2.03 | 2.5 | +23.2% |
| `rail-drag` | `draw.p50_ms` | 1.16 | 1.411 | +21.6% |
| `rail-startup-normal` | `startup.first_frame_ms` | 317.044 | 372.52 | +17.5% |
| `rail-drag` | `frame_deltas.p95_ms` (info) | 4.685 | 5.471 | +16.8% |
| `rail-startup-normal` | `startup.loaded_ms` | 300.045 | 349.238 | +16.4% |
| `focus-live-large` | `tick_cost.draw.p50_ms` | 1.082 | 0.922 | -14.8% |
| `focus-live-large` | `tick_cost.apply.p50_ms` | 0.296 | 0.25 | -15.5% |

**The board suite was re-seeded.** A second full run on the same tree failed the gate
on one metric: `board` `tag_filter.key_and_draw.p50_ms` came in at 3.251 against 2.916
(+11.5%), and its runs ranged from 2.75 to 3.85 ms. So the board was re-seeded with
`--update-baselines --only board --runs 10`, and a further 5-run check of the board
passed (11 of 11 ok). That later session was busier, though: the board's drag per move
went from 8.9 to 12.7 ms with no code change. **The machine's load changes from session
to session by more than the gate allows.** Re-seed every suite with `--runs 10` on a
quiet machine before trusting a failure.

**Worth a look in the whole-app render work:**
- The rail alone got slower to draw since its first recording: the drag draw is
  +22%, and a live tick's apply and draw are +64% and +26%. The rail has gained
  features since then (project groups, hue cards, the shell's uncached rail), and the
  focus-shell figures moved the other way. That suggests real added cost in the
  rail's own render, not noise.
- `rail-startup-normal` is 55 ms slower to its first frame than the first recording,
  while `large` and the focus view are not. On its own that is weak evidence: startup
  varies the most between sessions.
