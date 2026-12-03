# 0091 — perf record

## Definitions

Seeded on the unoptimised tree (the harness-definitions commit `9e0a249`, before any
optimisation), as V11 asks:

```powershell
pwsh scripts/gpui-perf.ps1 --update-baselines --runs 10 --only 'board,rail-idle-pulsing,all-surfaces'
```

### The board's first frame moved, by definition

| | value | rule |
|---|---|---|
| old baseline (`5396b67`, median of 10) | 393.0 ms | one frame after the board was seen loaded |
| new baseline (`9e0a249`, median of 10) | 402.9 ms | two frames after loaded, the rail's and focus's rule |

The board's stamp now waits for the frame after the one that drew the loaded board has
presented, the same `on_next_frame` inside `on_next_frame` the rail's startup uses, so
the board, rail and focus first frames compare. The ~10 ms rise is the extra frame at the
display's refresh interval, not a slowdown. The entry's `historical` value (399.2 ms) is
an older recording under the old rule.

Updating the board suite re-seeds every board metric. Three came out `improved` against
the old baselines (drag per move draw 12.67 → 9.69 ms, dispatch menu 13.47 → 11.64 ms,
tag filter key 3.76 → 3.31 ms) with no code change to those paths in this commit. They
are run-to-run and machine drift since `5396b67`, now recorded as the starting point;
the other board metrics moved by under 5%.

### New suites

| suite | metric | seeded (median of 10) | gated |
|---|---|---|---|
| `rail-idle-pulsing` | `live.group_renders_per_s` | 135.59 /s | yes (lower is better) |
| `rail-idle-pulsing` | `live.cpu_percent_of_one_core` | 13.35 % | info |
| `all-surfaces` | `memory_all_surfaces.private_working_set_mib` | 41.9 MiB (budget 60) | yes |
| `all-surfaces` | `board.first_show_ms` | 32.8 ms | info |

`all-surfaces` shows the board (the TopBar's switch), Focus again and an Info toast. It
does not open a menu: the lane's worktree menu opens only from a right-click and the run
doesn't synthesise input, so the report says `all_surfaces.menu: false` with the reason.
`board.first_show_ms` is small today because the board is built and loaded at startup;
it is there so that a lazy board shows the load moving to the first switch.

Startup phases from one `all-surfaces` run (process age, ms): `main` 43.7,
`platform_start` 43.8, `platform_ready` 93.0, `app_run` 304.4, `gpui_init` 308.5,
`fonts` 310.0, `theme` 310.0, `backend` 310.3, `window_opened` 354.0,
`first_root_render` 354.4, `loaded` 366.2, `first_frame` 392.7. Most of the floor is
between `with_assets` and the `run` callback (~210 ms, the platform's startup inside
`run`).

### The one-sided render rate didn't break the live suites

```powershell
pwsh scripts/gpui-perf.ps1 --only 'rail-live-large,focus-live-large' --runs 3 --no-confirm
```

`rail-live-large` passed: every metric `ok`, group renders 152.2 /s against 152.2.
`focus-live-large` passed its checks and its render rate (153.0 against 152.4), but
flagged `tick_cost.apply.p50_ms` (0.312 against 0.250) and `tick_cost.draw.p50_ms`
(1.232 against 0.922). With confirmation (`--runs 5`) only draw stayed over the line
(1.049, +13.8%). An interleaved A/B of the parent commit's binary against this one
(6 rounds each, same args) gave draw p50 0.953 vs 1.122 ms, but apply (which has no
stamp in it) also moved, 0.245 vs 0.279, and the spreads overlapped (0.78–1.17 vs
0.90–1.52). The one real cost found was `stamp` reading the process clock before
checking whether the name was already stamped, on every root render; it now checks
first (a follow-up commit). Re-run with that fix (8 rounds each): draw p50 0.996 vs
1.019 ms, apply 0.257 vs 0.256 ms, the same within noise. The parent binary is itself over the old baseline, so
the flag is drift on this machine since `5396b67`, not this change. The focus-live
baselines are left as they are; this stage doesn't re-seed them.

## Demand vsync

The vendored `gpui-pre-windows` 0.3.14 with `perf/gpui-patches/0001-demand-driven-vsync.patch`.
`pwsh -File perf/gpui-patches/apply.ps1 -Check` passes (and fails when a vendored file is
touched). The vendored unit tests, run once:

```powershell
cargo test --manifest-path gpui/vendor/gpui-pre-windows/Cargo.toml -j 4 --target-dir target/vendor-test frame_demand
```

13 passed, 0 failed (wants_frame and the linger, the env switch and mode name, hidden windows
neither keeping the thread awake nor losing their demand, park / invalidate-now / wait as a
pure step, the DirectManipulation status rule, the counters, the patch list). The release
build of the app shows no warnings from the vendored crate.

### The stage's perf check

```powershell
pwsh scripts/gpui-perf.ps1 --only 'rail-idle-reduced,rail-idle-pulsing,rail-drag,focus-typing-mock,focus-smoke-mock,rail-startup-normal,board' --runs 3 --no-confirm
```

Every run passed its checks, including the new `env.vsync == "demand"` on each suite and
`live.presents_per_s >= 10` on `rail-idle-pulsing`. The machine was at about 77% CPU load
(other applications) for the whole session, and the gate flagged 14 metrics, among them
startup (+72%) and the board's synchronous redraws (+40 to +125%), which frame scheduling
can't reach. `rail-idle-reduced` came out **0.16%** against a 2.5% baseline (`improved`),
`rail-idle-pulsing` 131.8 group renders/s (ok), 21.2% CPU (info), 10.99 presents/s (new).

### Interleaved A/B against the previous commit's binary

`3976963` (A) and this tree (B), both `--features perf`, the same app arguments as the suites,
alternating which goes first each round, in the same loaded session. Medians:

| metric | A | B | delta | rounds |
|---|---|---|---|---|
| idle (reduced motion) CPU | 2.34% | **0.16%** | −93% | 5 |
| idle paints / presents per s | — | 0 / 0 | | 5 |
| pulsing CPU | 14.98% | 14.67% | −2% | 5 |
| pulsing group renders/s | 133.05 | 135.57 | +2% | 5 |
| pulsing paints / presents per s | — | 227.9 / 11.3 | | 5 |
| startup (rail, normal) first frame | 684.5 ms | 699.1 ms | +2% | 5 |
| typing `ui_read_to_presented` p50 | 1.64 ms | 1.65 ms | +0.3% | 8 |
| rail-drag draw p50 | 1.97 ms | 1.85 ms | −6% | 8 |
| board first frame | 914.1 ms | 799.0 ms | −13% | 8 |
| board whole-window redraw p50 | 14.58 ms | 12.24 ms | −16% | 8 |
| board one-row redraw p50 | 1.79 ms | 1.35 ms | −25% | 8 |
| board tasks-changed draw p50 | 4.92 ms | 4.03 ms | −18% | 8 |
| board drag per move draw p50 | 12.72 ms | 13.39 ms | +5% | 8 |
| board tag-filter key p50 | 3.88 ms | 4.16 ms | +7% | 8 |

The first 5-round pass had typing at +12% and board drag per move at +16%; the 8-round pass
of those suites alone put typing at +0.3% (each round's A and B within 0.07 ms of each other)
and the board metrics moving both ways, with ranges overlapping everywhere. The gate's flags
are the session's load, not this change; no baseline is touched.

Pulsing still paints at the display rate (228/s on this 240 Hz display): GPUI's frame pacer
defers the sprite-capped frames with `schedule_frame` + `wake_platform` every vblank (V3), so
only the presents (11/s) follow the pulses. That is unchanged by this patch, as planned.

### Manual run

`target/release/keitora-gpui.exe --view focus --terminals mock`, started by a script that
kept its state file in a scratch `LOCALAPPDATA` and stopped it by its own PID; once as is and
once with `KEITORA_GPUI_VSYNC=always`. Both: the window painted fully at 1280x800, repainted
at 984x611 after a `SetWindowPos` resize, its pixels changed after posted mouse moves over
the rail (pulses animate there too, so that alone doesn't isolate hover) and after a posted
click there (the click moved focus off the terminal: its cursor
went hollow), and it stayed alive. Screenshots were checked by eye.

## Scene pulses

The work dots, the header's needs-input ring and the needs-input status block are stacks of
SVG sprites (`assets::pulse`: the glow under the shape, the ring's edge between) animated by
`TimedTransformation` alphas on GPUI's shared clock; no group carries an `Animation` any more.
The block's shape and glow are generated per size (`keitora/pulse/block-14x{h}.svg`,
`block-glow-14x{h}.svg`, h from `lane_height`). Reduced motion draws the old static quads.
The pane's attach spinner is a scene rotation (900 ms, capped at 30 fps).

**Coordination:** the spinner's overlay in `focus/pane.rs` changed (a few lines, outside the
feed and paint path); nothing else in the pane moved.

### Screenshot gate

`--pulse-pose peak|rest` (screenshot only) holds every sprite at that pose. Captured
`--view rail --scenario normal --expanded <all four> --height 1500`, dark and light, at peak,
at rest and the static (reduced-motion) look, and compared zoomed in:

- **feGaussianBlur kept.** resvg rasterises the blur smoothly: no banding, nothing clipped at
  the padded canvas (a test rasterises every sprite and checks the edge rows are near zero),
  and the glow sits under the lane cards and inside the group card as the box shadow does.
  No radial gradient was needed.
- **Rest** is the shapes at full alpha with no glow (the block and ring at rest look like the
  static block without its halo, as the CSS keyframe's 0% does). **Peak** is the shape at
  0.55 over the full glow, a soft halo in the block's colour in both themes.
- **Fidelity against today's box shadows:** GPUI's `BoxShadow::blur_radius` is used as σ by
  the shader (`prepare_blurred_rounded_rect(…, shadow.blur_radius)`), so its halos are about
  twice as wide as the CSS ones. The sprites follow CSS (σ = blur / 2, V6), so the work
  dot's halo is tighter and brighter than the static look's; the block's peak glow
  (`11px 1px`) reads about as wide as the static `10px` shadow. Recorded in `FRICTION.md`.
- Screenshots aren't committed (`gpui/results/screenshots/` holds none).

### Perf check

```powershell
pwsh scripts/gpui-perf.ps1 --only 'rail-live-large,focus-live-large,rail-idle-pulsing,rail-idle-reduced' --runs 3 --no-confirm
```

| suite | metric | baseline | median | verdict |
|---|---|---|---|---|
| rail-live-large | group renders/s | 152.2 | 20.37 | improved |
| rail-live-large | CPU | 15.30% | 5.46% | improved |
| rail-live-large | draw p50 | 0.685 ms | 0.846 ms | REGRESSED (see A/B) |
| focus-live-large | group renders/s | 152.4 | 20.38 | improved |
| focus-live-large | CPU | 16.71% | 5.93% | improved |
| focus-live-large | draw p50 | 0.922 ms | 1.114 ms | REGRESSED (see A/B) |
| rail-idle-pulsing | group renders/s | 135.6 | 0.00 | improved (check `<= 1` holds) |
| rail-idle-pulsing | CPU | 13.35% | 3.59% | info: better |
| rail-idle-pulsing | presents/s | — | 14.99 | info (check `>= 10` holds) |
| rail-idle-reduced | CPU | 2.5% | 0.16% | improved |

Paints/s stay at the display rate while pulses run (238/s live, 240/s pulsing; V3).
The live suites' remaining 20.4 group renders/s are the ticks' changed groups (4.17 a tick at
4 ticks/s), which the next stage targets.

### Interleaved A/B against the previous commit's binary

`258e1e8` (A) and this tree (B), both `--features perf`, the suites' app arguments,
alternating which goes first each round. Medians:

| suite / metric | A | B | delta | rounds |
|---|---|---|---|---|
| rail-live-large CPU | 18.43% | 6.64% | −64% | 10 |
| rail-live-large group renders/s | 149.8 | 20.4 | −86% | 10 |
| rail-live-large draw p50 | 1.187 ms | 1.043 ms | −12% | 10 |
| rail-live-large apply p50 | 0.356 ms | 0.326 ms | −8% | 10 |
| focus-live-large CPU | 17.88% | 6.72% | −62% | 6 |
| focus-live-large draw p50 | 1.365 ms | 1.151 ms | −16% | 6 |
| rail-idle-pulsing CPU | 15.77% | 3.90% | −75% | 5 |
| rail-idle-pulsing group renders/s | 135.6 | 0 | −100% | 5 |
| rail-idle-pulsing presents / paints per s | 12.2 / 227 | 15.0 / 239 | | 5 |
| rail-idle-reduced CPU | 0.00% | 0.31% | noise (0–0.31 both) | 5 |

The first 6-round pass had rail-live-large draw p50 at +40% (and apply, which has no sprite
in it, at +32%) with ranges overlapping (0.74–1.07 vs 0.63–1.51); the 10-round pass of that
suite alone put B 12% faster. The gate's draw flags are the machine's load, not this change;
no baseline is touched.

### Visual run

`keitora-gpui --view rail --scenario normal --expanded <all four> --tick-ms 0` (the perf
build, a scratch `LOCALAPPDATA`, stopped by its own PID), six window captures 270 ms apart:
every capture differed from the first only over the pulsing dots, the ring and the waiting
block, which visibly fade and glow between frames.

## Rail tick

### Profile first

`store::tests::profile_the_tick` (`#[ignore]`; `cargo test --release -p keitora-gpui -- --ignored
--nocapture profile_the_tick`): the `large` scenario with all 12 groups open, 400 mock ticks, each
tick's updates as one batch as `tick_cost` builds it, plus every tick's stats update alone (the
app's pump applies each event as its own batch). Release build, mean per tick, three runs agreed
within 3%:

| part | before (µs) | share | after (µs) | share |
|---|---|---|---|---|
| whole tick (apply_all + focus + board + group caches) | 199.6 | 100% | 82.7 | 100% |
| `apply_all` | 145.3 | 72.8% | 71.0 | 85.8% |
| of which `build_input` (per rebuild) | 45.4 | 22.8% | 47.7 | — |
| of which `build_groups` (per rebuild) | 45.4 | 22.7% | 47.7 | — |
| of which `subtitle` + `props_for` (per rebuild) | 7.2 | 3.6% | 7.6 | — |
| `focus_target` | 0.5 | 0.2% | 0.0 | 0.0% |
| `board_inputs` | 3.3 | 1.6% | 1.3 | 1.5% |
| `Cache::new` / group caches (4.25 changed groups) | 50.5 | **25.3%** | 10.5 | 12.7% |
| stats-only batch (apply_all + focus + board) | 148.5 | | **0.8** | |

The per-rebuild rows are measured once per tick on the post-tick state, so "after" they no
longer add up to `apply_all`: about half the mock's ticks change nothing a group reads (only
stats, plus an unchanged activity poll), and those now skip the rebuild. `Cache::new` was
25% of a tick (≥ 20%), so the lane-label reuse was built: 0.15 lanes rebuilt per tick instead
of every lane of 4.25 groups.

### What changed

- **Slots.** `Update::slot()` names the slot an update writes; `Slot::feeds_groups / _focus /
  _board` pin what reads it (a test pins every slot, and one checks the classification
  against a full rebuild: the offline scenario's daemon, stats, recovery, deps and providers
  move no group). `apply_all` rebuilds the groups only when a group slot changed or a label
  went stale, else recomputes the dock alone. `set_restart_requesting` is dock-only too.
- **`RailDock`.** The dock is its own view, notified alone on a dock change and drawn
  `.cached()` by the root; the root is notified on list changes only. A cached view needs a
  definite size, so the dock draws uncached once per model shape (anything but the card's
  readings), records its laid-out height in prepaint, and is cached at that height after;
  a height that still moves is corrected on the next frame.
- **Focus and board on change.** `RailView::sync` rebuilds `focus_target()` only when
  projects, the current project, worktrees or the daemon changed (or the rail's own state
  moved: every UI `recompute` marks both), and `board_inputs()` only for projects, current,
  worktrees or sessions. The equality guards are unchanged, so the events are identical.
  In focus view this saves the `board_inputs` deep clone on ticks without session changes
  and the `focus_target` build on nearly every tick; together about 2 µs a tick, small.
- **Lane labels kept.** `GroupView::set_props` updates its `Cache`: ids, monogram and
  palette stay (a view's key never changes), the header and subtitle are re-derived, and a
  lane's `LaneLabels` are kept when its name, task, activity branch and workflow and its
  hint badge are unchanged (exactly what `LaneLabels::new` reads, a little wider than
  "the whole `LaneModel`", which changes on every session tick).

**Departure: the rail root still renders on a stats tick.** GPUI marks every ancestor of a
notified view dirty (`Window::mark_view_dirty`), and the window root always renders, so a
dock notify re-renders the root's thin layout (reusing every cached group and the dock's
siblings). What the test pins instead: a stats-only update re-renders the dock, no group,
and does not notify the root; a group-only update reuses the dock. `rail_renders_per_s`
is unchanged (4.15/s, one per drawn tick frame).

### Perf check

```powershell
pwsh scripts/gpui-perf.ps1 --only 'rail-live-large,focus-live-large,rail-drag,board' --runs 3 --no-confirm
```

PASS: 22 gated, 0 regressed, 9 improved. Against the baselines: rail-live-large apply p50
0.230 → 0.024 ms, CPU 15.3 → 4.52%, draw 0.685 → 0.685 ms; focus-live-large apply 0.250 →
0.020 ms, draw 0.922 → 0.787 ms, CPU 16.7 → 5.93%; rail-drag draw 1.411 → 1.520 ms (ok); the
board all ok or improved. (Other worktrees were running their own perf runs on the machine
around this one.)

### Interleaved A/B against the previous commit's binary

`2ca6b4d` (A) and this tree (B), both `--features perf`, the suites' arguments, alternating
which goes first each round. Medians:

| suite / metric | A | B | delta | rounds |
|---|---|---|---|---|
| rail-live-large tick apply p50 | 0.271 ms | 0.033 ms | −88% | 6 |
| rail-live-large tick draw p50 | 0.849 ms | 0.881 ms | +4% (ranges overlap) | 6 |
| rail-live-large CPU | 5.86% | 5.39% | −8% | 6 |
| rail-live-large group renders/s | 20.39 | 20.39 | 0 | 6 |
| rail-live-large rail renders/s | 4.15 | 4.15 | 0 | 6 |
| focus-live-large tick apply p50 | 0.303 ms | 0.033 ms | −89% | 8 |
| focus-live-large tick draw p50 | 1.175 ms | 1.123 ms | −4% | 8 |
| focus-live-large CPU | 6.48% | 6.17% | −5% | 8 |
| rail-drag draw p50 | 1.638 ms | 1.571 ms | −4% | 6 |

The first 6-round focus pass had draw p50 at +11% (A 0.91–1.18, B 0.93–1.76); the 8-round
pass of that suite alone put B 4% faster. Draw moves within noise either way: the tick's
frame still re-renders the changed groups and the root. No baseline is touched.

## Startup

### Before: where the time goes

```powershell
pwsh scripts/gpui-perf.ps1 --only 'rail-startup-normal,focus-startup-large,board,all-surfaces' --runs 3 --no-confirm
```

On `e28aefc`, the machine at about 90% CPU from other work (the gate flagged every startup and
board timing at +24 to +51%, the load, not a change). Median phases (process age, ms):

| phase | rail-startup-normal | focus-startup-large | all-surfaces | board |
|---|---|---|---|---|
| `main` | 53.7 | 67.0 | 57.5 | 58.6 |
| `platform_ready` (after `application()`) | 109.3 | 121.8 | 109.4 | 121.6 |
| `app_run` (the launch callback) | 412.3 | 380.8 | 381.2 | 371.3 |
| `gpui_init` | 419.7 | 388.1 | 389.8 | 379.3 |
| `fonts` | 421.5 | 389.9 | 391.3 | 380.9 |
| `theme` | 421.6 | 390.0 | 391.4 | 381.0 |
| `backend` | 421.8 | 390.5 | 391.8 | 381.3 |
| `window_opened` | 478.2 | 444.4 | 439.2 | 428.5 |
| `loaded` | 487.9 | 458.2 | 453.0 | 444.3 |
| `first_frame` | 516.7 | 490.2 | 484.2 | 501.1 |

`board.first_show_ms` 42.7 (the board is built at startup; only its read moves to the switch).
Memory: rail 26.4, focus 31.7, all-surfaces 42.2, board 41.9 MiB.

So: the font registration (1.5–1.9 ms) and the second `Theme::change` (0.1 ms) are nothing;
GPUI's init is 7–8 ms; the mock backend under 1 ms. The window (from `backend` to
`window_opened`) is 47–56 ms; the first two frames after `loaded` 29–57 ms. The one big block
is **`platform_ready` → `app_run`: 260–300 ms**, all inside GPUI's `run` before it calls the app.

### Attributing the platform's `run`

A scratch build of the vendored `gpui-pre-windows` with timestamps (collected in memory and
printed once, since each `eprintln!` to a redirected stderr cost ~9 ms on this machine and
skewed the first attempt) at each step of `WindowsPlatform::new`, `run`, `connect_initially`,
`DirectXDevices::new`, `displays()` and `open_window`; `--startup-perf --view focus --scenario
large`, 5 runs, the same load. Per step (ms, range over runs):

| where | step | ms |
|---|---|---|
| `WindowsPlatform::new` (`application()`) | `OleInitialize` | 3–6 |
| | `DirectWriteTextSystem::new` | 28–39 |
| | platform window (`CreateWindowExW`) | 4–8 |
| | drag-and-drop helper (`CoCreateInstance`) | 12–16 |
| | the rest (class, power status, executors, icon, package identity) | < 1 |
| `WindowsPlatform::run` → `connect_initially` | `GraphicalEnvironment::detect`, `check_can_show_windows` | < 0.1 |
| | `CreateDXGIFactory2` | 18–28 |
| | adapter 0 (the discrete GPU) | 0.1 |
| | **`D3D11CreateDevice`** (+ feature check) | **195–283** |
| | vsync thread start | 0.1 |
| GPUI core's callback before the app's | `displays_changed` (2 monitors, `EnumDisplaySettingsW` each) | < 0.1 |
| `App::open_window` | `WindowsWindow::new` (HWND, DirectComposition, swap chain) | 36–41 |

GPUI core's `Application::run` does nothing else before the callback (it calls
`platform.run`, then `displays_changed`, then the app). So the ~210–300 ms is
`D3D11CreateDevice` loading the NVIDIA user-mode driver, plus ~20 ms for the DXGI factory, on
the main thread, with nothing else running.

The device is needed for the first window (the renderer, DirectComposition and the swap chain
are built on it), so it can't move after the first frame, but nothing before the window needs
it: **patch `0002-early-directx-devices`** starts creating the devices on a `DirectXDevices`
thread at the top of `WindowsPlatform::new`, and `run` joins it. The driver then loads while
the platform builds OLE, DirectWrite, its window and the drag-and-drop helper (~50 ms of the
critical path). An early failure is retried on the main thread exactly as upstream creates the
devices; a platform that starts headless drops them; `KEITORA_GPUI_DEVICES=serial` restores
upstream (`debug_state` reports `"devices": "early" | "serial"`). Creating them off the main
thread is what upstream itself does after a device loss (the vsync thread recreates them and
posts them over). Joining later (at the first `open_window`) would also overlap GPUI's and the
app's init, but that is only ~10 ms more and moves where a DirectX failure surfaces, so the
join stays in `run`. Vendored tests: 40 passed (7 new in `early_devices`: the switch, the mode
name, an early success used without creating again, an early failure created again, the
retry's error reported, no early creation creating now, off holding no thread).
`apply.ps1 -Check` passes.

#### Interleaved A/B (the platform patch alone)

`e28aefc` (A, built in a throwaway worktree with its own target dir) and A + patch 0002 (B),
both `--features perf`, the suites' arguments, alternating which goes first each round, 8
rounds, the machine still under heavy load (`main` itself 66–78 ms). Medians (ms):

| suite | metric | A | B | delta |
|---|---|---|---|---|
| focus-startup-large | first frame | 558.7 | 501.7 | −57.0 (−10%) |
| focus-startup-large | `platform_start` → `app_run` | 367.3 | 308.0 | −59.3 |
| all-surfaces | first frame | 569.3 | 510.8 | −58.5 (−10%) |
| all-surfaces | `platform_start` → `app_run` | 367.4 | 310.0 | −57.4 |
| rail-startup-normal | first frame | 547.9 | 525.0 | −22.9 (−4%) |
| rail-startup-normal | `platform_start` → `app_run` | 368.7 | 333.2 | −35.5 |

Memory is unchanged (focus 32.4 vs 32.1, all-surfaces 42.1 vs 42.5 MiB) and so is the window
(`backend` → `window_opened` 57–63 ms both). The rail's smaller gain had one B round at 5.2 s
(a stall of the whole machine) and wider spreads; `platform_start` → `app_run` still moved
35 ms.

### The app's part

Guided by the phases, each item kept only where it helped or cost nothing:

- **Second `Theme::change`: left.** `fonts` → `theme` is 0.1 ms; skipping the second build saves
  nothing measurable.
- **Fonts: left.** Registering the five faces is 1.5–1.9 ms, far under the ~20 ms line.
- **Lazy `BoardView`: kept.** `FocusShell` builds the board on its first show (`--view board`
  builds it at start); `board_or_build` is the accessor the perf runs and screenshots use. In
  focus view the board, its two side lanes and its row views are never made: −1.6 MiB private
  working set after load (focus-startup-large) and −2.0 MiB with every surface shown, no
  measurable time either way (`app_run` → `loaded` within ±3 ms). `board.first_show_ms`, which
  now includes the build, moved by +1.7 ms (31.6 → 33.3 ms median): the build is moved, not
  hidden, and it is small. Tests: focus starts with no board and no board read; the first
  TopBar switch builds the board and shows it loaded, and switching back and forth keeps the
  same board; `--view board` builds it at start, loaded.
- **Clip cleanup: deferred.** `cleanup_clip_dir` runs on the background executor once the
  window is open (focus and board views, never for a screenshot). With an empty clip folder it
  was already well under a millisecond, so this is for the user whose folder has 50 images.
- **Brand mark: right-sized.** `gpui/app/assets/keitora-mark.png` is 52×47 (2× the 26 px box
  it is fitted into, the source's aspect), generated once from `src/assets/keitora-mark.png`
  (473×431): 6.6 KB of PNG and ~10 KB decoded instead of 169 KB and ~815 KB. A test pins the
  size against the box and the source's aspect. `Image::from_bytes` takes a `Vec<u8>`, so the
  `to_vec` stays (now a 6.6 KB copy, once). Part of the −1.6 to −2.0 MiB above, and the board
  view's −1.8 MiB after settle (its board is built at start either way).
- Nothing else in the app's phases is over 10 ms: GPUI's own init (7–8 ms) and the window
  (`backend` → `window_opened`, 40–47 ms, of which ~37 ms is `WindowsWindow::new` in the
  platform) remain.

Screenshots (dark and light, focus view and board, `--scenario normal`) were checked by eye:
the mark is crisp at 1×, both themes as before.

### After: the same run

The same `gpui-perf.ps1` run on this tree, with another worktree running its own perf suites
on the machine at the same time (the gate again flagged every timing at +14 to +83%; the board's
redraws, which nothing here touches, among them, so the load, not this change; no baseline is
touched). Medians of 3, before → after:

| suite | first frame (ms) | `platform_ready` → `app_run` (ms) | memory (MiB) |
|---|---|---|---|
| rail-startup-normal | 516.7 → 451.5 | 303.0 → 218.9 | 26.4 → 26.2 |
| focus-startup-large | 490.2 → 454.6 | 259.0 → 218.8 | 31.7 → 30.4 |
| all-surfaces | 484.2 → 430.4 | 271.8 → 209.4 | 42.2 → 41.1 (every surface) |
| board | 501.1 → 486.8 | 249.7 → 212.1 | 41.9 → 40.5 (after settle) |

`board.first_show_ms` 42.7 → 41.8 (the build now inside it; the interleaved A/B below is the
measurement that holds the load still).

### Interleaved A/B: both commits

Three binaries, all `--features perf`, the suites' arguments, alternating the order each
round, in one session (lighter load than the first: `main` 46–55 ms): **A** `e28aefc` (built
in a throwaway worktree with its own target dir, since removed), **B** A + the platform patch,
**C** B + the app's part (this tree). 8 rounds of the startup suites, 4 of `board`, then 8 more
of `board` for B and C. Medians:

| suite | metric | A | B | C | C − A |
|---|---|---|---|---|---|
| rail-startup-normal | first frame (ms) | 417.5 | 352.3 | 377.8 | −39.7 (−10%) |
| focus-startup-large | first frame (ms) | 431.8 | 373.3 | 386.2 | −45.6 (−11%) |
| all-surfaces | first frame (ms) | 405.5 | 348.5 | 360.3 | −45.2 (−11%) |
| board (4 rounds) | first frame (ms) | 447.1 | 409.1 | 436.9 | −10.2 |
| board (8 more, B vs C) | first frame (ms) | | 439.7 | 402.9 | |
| all three startup suites | `platform_ready` → `app_run` (ms) | 218–230 | 165–176 | 176–189 | −42 to −45 |
| all-surfaces | `board.first_show_ms` | 32.8 | 31.6 | 33.3 | +0.5 |
| focus-startup-large | private working set after load (MiB) | 32.4 | 32.2 | **30.6** | −1.8 |
| all-surfaces | private working set, every surface (MiB) | 41.8 | 42.5 | **40.5** | −1.3 |
| rail-startup-normal | private working set after load (MiB) | 26.4 | 26.5 | 26.6 | 0 |
| board | private working set after settle (MiB) | 42.0 | 41.7 | **40.2** | −1.8 |

B and C differ only in the app's part, which touches nothing before `app_run`, yet C's
`platform_ready` → `app_run` came out 10–17 ms above B's: that is the run-to-run spread (the
8-round board pass put C 37 ms *ahead* of B, `app_run` → `first_frame` 134.0 vs 117.2 ms). The
app's part is time-neutral (`app_run` → `loaded` A 61.0 / B 61.7 / C 58.9 ms on all-surfaces)
and saves 1.3–1.8 MiB wherever the TopBar shows; the platform patch is the −40 to −58 ms.

### The floor

C's phases, as spans (ms, medians of 8):

| span | rail-startup-normal | focus-startup-large | all-surfaces | board |
|---|---|---|---|---|
| process start → `main` (loader, DLL imports) | 49.8 | 52.9 | 47.5 | 51.2 |
| `main` → `platform_ready` (`WindowsPlatform::new`; the devices start here) | 56.3 | 53.1 | 54.6 | 55.5 |
| `platform_ready` → `app_run` (`run` waiting for the devices) | 185.1 | 188.8 | 175.7 | 174.0 |
| `app_run` → `backend` (GPUI and the app's init) | 9.6 | 8.8 | 8.9 | 8.8 |
| `backend` → `window_opened` (the window: HWND, DirectComposition, swap chain) | 41.2 | 42.6 | 39.4 | 43.6 |
| `window_opened` → `loaded` (views, first layout) | 10.7 | 11.9 | 11.6 | 14.3 |
| `loaded` → `first_frame` (two presented frames) | 25.9 | 29.0 | 27.6 | 52.3 |
| **first frame** | **377.8** | **386.2** | **360.3** | **402.9** |

**300 ms isn't met on this machine, and the floor is the platform's.** From `main`, the
DirectX devices take ~230 ms to exist (the DXGI factory ~20 ms and `D3D11CreateDevice`
loading the discrete GPU's driver ~200–250 ms; `WindowsPlatform::new`'s ~55 ms now runs
inside that rather than before it). Adding the process start (~50 ms), the window (~40 ms)
and two frames (~27 ms; the board's two frames are its loaded board's) gives ~345 ms with an
app that costs nothing; the app's own share is ~20 ms (init 9, views and layout 11–14). What
could still move is platform work: joining the devices at the first `open_window` instead of
in `run` would overlap GPUI's and the app's ~9 ms; creating the window's HWND before the
devices are joined would overlap part of the window's ~40 ms. Neither is worth a further
patch for ~10–20 ms. The rest is the driver.

## Results

### How it was measured

One interleaved A/B session on 2026-11-29, 09:21–09:55 local time, in the orchestrator's quiet
window. Other worktrees had paused their heavy runs, and the quiet check before it showed 9–17% CPU
with no compiler or perf process running.
- **A** is `06299c0`: trunk `8fd85bc` plus only this task's harness definitions. It is
  built in a throwaway `git worktree` with its own target dir, both since removed, and runs
  upstream `gpui-pre-windows` with no patch, so its reports carry no `env` block and no
  presents/paints counters.
- **B** is `63065c8` (HEAD).

Both are `--release -j 4 --features keitora-gpui/perf`, and both are on trunk's new pane path
(`ByteStream::pump`), the app shell and the taskbar badge. Each side's `gpui-perf.exe` ran
from its own checkout with `--app` pointing at its own binary, as `--runs 3 --no-confirm` with
a scratch `--baselines` copy, and with `KEITORA_CONFIG_HOME` / `KEITORA_HOME` set to an empty
scratch folder. The order alternated A B / B A / A B, so each metric has 9 runs a side over
3 rounds. The suites were `rail-startup-normal`, `rail-startup-large`, `focus-startup-large`,
`all-surfaces`, `rail-live-large`, `focus-live-large`, `rail-idle-reduced`,
`rail-idle-pulsing`, `board` and `rail-drag`; then `focus-typing-mock` and
`focus-smoke-mock` over 2 rounds (6 runs a side). Every run passed its suite's checks. Medians
are over all runs of a side.

Round 3 (09:40–09:50) caught a burst of machine load that moved both sides (A's startups +24%,
B's drag draw p95 3.4 ms). The interleaving spreads it over both, so the medians stand.

A first attempt ran HEAD's app on both sides: the harness resolves `keitora-gpui` from the
working directory, not from beside `gpui-perf.exe`. It was caught from the report's `commit`
and `env` fields and discarded; that is why the A/B now passes `--app`.

### P8 budgets, before → after

**Idle CPU < 1% with no pulses** (`rail-idle-reduced`, reduced motion, no ticks, 10 s):

| | A | B | budget |
|---|---|---|---|
| CPU of one core | 2.34% (2.03–3.28) | **0.00%** (0–0.31) | **met** |
| paints / presents per s | (not counted) | 0 / 0 | |

**First frame < 300 ms per view** (process start → two frames after loaded):

| suite | A | B | delta | budget |
|---|---|---|---|---|
| `rail-startup-normal` | 389.1 ms | 358.4 ms | −30.7 (−8%) | not met |
| `rail-startup-large` | 381.3 ms | 317.9 ms | −63.4 (−17%) | not met (18 ms over) |
| `focus-startup-large` | 371.5 ms | 339.7 ms | −31.8 (−9%) | not met |
| `all-surfaces` (focus) | 398.9 ms | 344.2 ms | −54.7 (−14%) | not met |
| `board` | 427.7 ms | 346.3 ms | −81.5 (−19%) | not met |

**Memory < 60 MiB with every surface loaded** (`all-surfaces`: focus, then the board, focus
again and a toast, 1.5 s settle):

| | A | B | budget |
|---|---|---|---|
| private working set | 42.3 MiB | **40.7 MiB** | **met** (19 MiB under) |
| `board.first_show_ms` (info; B builds the board here) | 34.2 ms | 31.6 ms | |
| board view after settle | 42.6 MiB | 40.3 MiB | |
| focus view after load | 32.1 MiB | 30.8 MiB | |
| rail live, after 10 s of ticks | 37.6 MiB | 39.2 MiB (+1.6, the pulse sprites' atlas) | |

**The 10% gate.** Each side's runs against the committed baselines:
- A passed round 1 and failed rounds 2 and 3, on load: the board's redraws and, in round 3,
  every startup.
- B passed rounds 1 and 2 (24 and 18 metrics `improved`, none regressed). Round 3 flagged
  `rail-startup-normal` first frame (+10.8%) and `rail-drag` draw (+42.7%), both inside that
  round's load burst.

The lock-in and the final full gate run follow below.

#### The startup floor

B's phases as spans, medians of 9 (ms):

| span | rail-normal | rail-large | focus-large | all-surfaces | board |
|---|---|---|---|---|---|
| process start → `main` | 43.2 | 41.5 | 43.1 | 42.9 | 41.5 |
| `main` → `platform_ready` (devices start on their thread) | 47.8 | 46.0 | 49.8 | 50.1 | 46.6 |
| `platform_ready` → `app_run` (waiting on the devices) | 161.6 | 144.4 | 148.8 | 151.5 | 139.1 |
| `app_run` → `backend` | 8.2 | 8.0 | 8.5 | 8.1 | 8.1 |
| `backend` → `window_opened` | 51.1 | 50.3 | 55.3 | 49.2 | 50.1 |
| `window_opened` → `loaded` | 9.2 | 10.4 | 11.6 | 10.8 | 14.1 |
| `loaded` → `first_frame` | 25.7 | 26.9 | 28.8 | 28.6 | 49.3 |

A's `platform_ready` → `app_run` is 188–216 ms. B's is 139–162 ms, the platform patch's ~50 ms.
A takes 5.6–6.1 ms from `app_run` to `backend` against B's 8.0–8.7: B starts on the shared
`gpui_kit` init, theme and fonts with the devices' thread just joined. That is ~2.5 ms, inside
the ~50 ms saved.

**Why 300 ms isn't met: the floor is the driver.** From `main`, the DirectX devices exist after
~190–210 ms (`main` → `app_run`). That is `D3D11CreateDevice` loading the NVIDIA user-mode driver
(~200–250 ms on its own, stage 005's attribution), with the platform's own ~47 ms now running
inside it. Add the process start (~42 ms), the window (HWND, DirectComposition and the swap
chain, ~50 ms) and two presented frames (~26 ms; the board's are its loaded board's, ~49 ms).
That gives **~305–320 ms with an app that costs nothing**. The app's own share is ~18 ms (init
8, views and layout 9–14). `rail-startup-large`, at 317.9 ms, sits on that floor. What's left is
platform work, at ~10–20 ms each: joining the devices at the first `open_window`, or creating
the HWND before the join.

### Live and idle suites

Medians of 9 runs; B's presents and paints come from the vendored platform's counters.

| suite | metric | A | B | delta |
|---|---|---|---|---|
| `rail-live-large` | CPU | 14.84% | 4.68% | −68% |
| | group renders/s | 158.3 | 20.38 | −87% |
| | rail renders/s | 16.0 | 4.19 | −74% |
| | **tick apply p50** | **0.246 ms** | **0.024 ms** | −90% |
| | tick draw p50 | 0.745 ms | 0.589 ms | −21% |
| | tick draw p95 (info) | 8.89 ms | 7.43 ms | −16% |
| | presents / paints per s | — | 15.7 / 238.4 | |
| `focus-live-large` | CPU | 16.39% | 4.84% | −70% |
| | group renders/s | 154.0 | 20.39 | −87% |
| | rail renders/s | 15.2 | 4.20 | −72% |
| | tick apply p50 | 0.247 ms | 0.021 ms | −92% |
| | tick draw p50 | 0.967 ms | 0.693 ms | −28% |
| | presents / paints per s | — | 15.7 / 238.4 | |
| `rail-idle-pulsing` | CPU (info) | 14.05% | 2.81% | −80% |
| | group renders/s | 136.7 | 0 | −100% |
| | rail renders/s | 11.7 | 0 | −100% |
| | presents / paints per s | — | 14.99 / 239.8 | |
| `rail-idle-reduced` | CPU | 2.34% | 0.00% | |
| | presents / paints per s | — | 0 / 0 | |

The live suites' 20.4 group renders/s are the ticks' changed groups (4.17 a tick at 4 ticks/s),
and their 4.2 rail renders/s are one root render per tick frame. Their ~15.7 presents/s are the
pulse sprites' 15 fps cap plus the tick frames. Paints stay at the display rate while anything
pulses (V3, owed below).

**Trunk's taskbar badge in the tick.** Both binaries run `RailStore::count_badge` on every batch.
It is a key check, plus a count over the active project's worktrees when the batch carried an
attention read. It doesn't show: B's whole tick apply is 0.021–0.024 ms (runs 0.02–0.05), and
A's 0.246 ms is +7% over the pre-badge baseline (0.23), inside the run spread (0.19–0.32). It
is under the ms unit's 0.05 floor either way.

### The other suites

| suite | metric | A | B | delta |
|---|---|---|---|---|
| `board` | whole-window redraw p50 | 9.36 ms | 7.74 ms | −17% |
| | roots-only / one-row / open-lane redraw p50 | 0.81 / 1.08 / 2.17 ms | 0.66 / 0.90 / 1.79 ms | −17 to −19% |
| | tasks-changed draw p50 | 2.64 ms | 2.27 ms | −14% |
| | drag per move draw p50 | 9.26 ms | 8.97 ms | −3% |
| | drag retarget (board notifies only) p50 | 0.92 ms | 0.76 ms | −18% |
| | dispatch menu p50 | 10.82 ms | 10.19 ms | −6% |
| | tag filter key p50 | 2.74 ms | 2.37 ms | −13% |
| `rail-drag` | draw p50 | 1.393 ms | 1.502 ms | +8% (runs overlap) |
| | draw p95 (info) | 1.72 ms | 1.76 ms | +2% |
| | frame deltas p50 / p95 (info) | 4.14 / 5.22 ms | 4.15 / 5.22 ms | 0 |
| `focus-typing-mock` | `ui_read_to_presented` p50 (gated) | 1.410 ms | 1.408 ms | 0 |
| | `frame_read_to_painted` p50 (info) | 2.26 ms | 2.33 ms | +3% |
| | `ui_presented_to_painted` p50 (info) | 0.68 ms | 0.82 ms | +22% |
| `focus-smoke-mock` | drag-select move → paint p50 (gated) | 8.14 ms | 8.15 ms | 0 |

Nothing in this task touches the board's render code, yet its redraws got 14–19% faster in
B, consistently over the rounds. The likely cause is less competing work on the UI thread.
In A, the vsync thread ran a frame on every vblank, and any pulse in the shell re-rendered its
view up to 15 times a second. This is not attributed further. `rail-drag` re-renders the dragged groups
on every move by design. Its draw now also paints the pulse sprite stacks, and B's 1.50 ms vs
A's 1.39 ms is within the runs' overlap (A 1.32–2.87, B 1.39–3.40). It is reported as
unchanged-to-slightly-worse, not locked in.

On typing, the gated UI hop is identical. `ui_presented_to_painted` (info) is +0.14 ms in B:
the present no longer lands on a window that the vsync thread is invalidating every vblank
anyway. The pane owner's harness is the place to look at it (coordination, below).

**Trunk's pane path doesn't fail the gate.** `focus-typing-mock` and `focus-smoke-mock` passed
in all 4 runs on both sides against baselines seeded before trunk's byte stream. Both are under
their baselines (typing 1.41 vs 1.527 ms), so neither is re-seeded.

### Vendored crate tests

`cargo test --manifest-path gpui/vendor/gpui-pre-windows/Cargo.toml -j 4 --target-dir
target/vendor-test` passed 40 of 40 at the startup stage. That covers both patches'
decisions: `frame_demand` (13) and `early_devices` (7), plus upstream's. `perf/gpui-patches/
apply.ps1 -Check` passes. The vendored crate was not changed after that run, so it was not
re-run here (the orchestrator restricted test runs for this pass).

### Coordination

- **Frame scheduling under every pane is on demand on Windows.** The vsync thread invalidates
  only windows that asked for a frame: `frame_waker`, `schedule_frame`, every present, plus a
  250 ms linger. The pane's eager present on the pump path (`present.rs`, `RedrawWindow`) still
  invalidates on its own and is unaffected. `focus-typing-mock` holds (above). The pane worktree
  should re-run its latency harness on top of this.
- **The attach spinner** in `focus/pane.rs` is a scene rotation (900 ms, 30 fps cap) instead of
  an `Animation` that re-rendered the pane. That is outside the feed and paint path.
- **`present.rs`'s module doc** still says that "a vsync thread invalidates" every window on
  every vblank. On Windows that is now true only under `KEITORA_GPUI_VSYNC=always`. It is left
  for the pane owner to reword.

### Owed

- **The frame pacer (V3).** While a sprite animates, GPUI's pacer (`gpui-pre`, `window.rs`)
  defers each capped frame with `schedule_frame` + `wake_platform`. So a pulsing window still
  gets ~240 `WM_PAINT`s a second while presenting only ~15. That is the rest of
  `rail-idle-pulsing`'s 2.8% CPU. Fixing it means patching `gpui-pre` itself.
- **macOS and Linux** are untouched by the vendored Windows crate. Their platforms already
  draw on demand. The scene pulses and the app-side changes apply there too, but no perf run
  was made on those platforms.
- The startup floor's remaining platform work (above), ~10–20 ms each, not worth a patch yet.

## Rail drift verdict

`baseline-drift.md` flagged the rail as slower than its first recordings:
- tick apply p50: 0.14 → 0.23 ms (+64%)
- tick draw p50: 0.545 → 0.685 ms (+26%)
- `rail-drag` draw p50: 1.16 → 1.411 ms (+22%)

**Measurement drift, not code:**
- **Outliers.** The historical apply (0.14) and tick draw (0.545) are one 20 s run from
  `e332d08`. That era's own re-measures put apply at 0.15–0.19 ms and draw at 0.93–1.33 ms, so
  the historical values were low draws from wide distributions. The drag's 1.16 ms is the
  midpoint of two runs in `FRICTION.md`.
- **The scenario grew.** Since then the `large` scenario's active group went from 8 to 12 lanes
  with task rows (`e2b21f7`). That is the group that changes on every tick and stays open
  through the drag, so each tick rebuilds and draws half as much again.
- **Throttling.** The old runs had GPUI's inactive-window throttle on.
- **`Cache::new` moved.** `a9cb841` moved it from `render` into `set_props`, i.e. into the
  timed apply. It was 25% of a tick in stage 004's profile (~50 µs of ~200 µs). That moved
  time from draw into apply rather than adding it.

**Real code:**
- `board_inputs()` and `focus_target()` rebuilt on every sync (`0d2086d`, `bb64926`): ~4 µs a
  tick in the profile, 1–2% of it.
- `watch_attention` (`942e82c`), and now trunk's `count_badge`, both too small to see.
- `group.rs`'s render has not changed since the drag's recording (`b3bcae9`).

So most of the +64% apply is the outlier baseline, the bigger group and `Cache::new`'s move. The
+22% drag draw is the outlier, the bigger group and today's run spread. On 2026-11-29 A
measured 1.39 ms, the same as the committed baseline; B's 1.50 ms overlaps it.

**What this task changed:**
- **Tick apply is 0.024 ms** (rail) and 0.021 ms (focus), against A's 0.246 / 0.247 ms today
  and 0.14 historically. The cause is `apply_all`'s slot classification, which skips the group
  rebuild for stats-only and unchanged batches (about half the mock's ticks), plus the kept lane
  labels: 0.15 lanes rebuilt a tick instead of every lane of ~4 groups.
- **Tick draw is 0.589 ms** (rail, −21% vs A today, 8% above the 0.545 historical) and
  0.693 ms (focus, −28%).
- **Drag draw is not improved** (1.50 vs 1.39 ms, within the runs' overlap). A drag
  re-renders the dragged groups by design, and they now carry sprite stacks. Its baseline is
  not touched.

## Quiet pass on the rebased tree

The orchestrator paused every lane (no build, test or app process from any worktree at
11:47). This branch, rebased onto `gpui-poc` `6a3a01bd`, is trunk plus this task, so the gate
doubles as the whole-trunk report. Mock backend only; `KEITORA_CONFIG_HOME` and
`KEITORA_GPUI_DATA_DIR` were fresh temp folders.

### Full gate, `--runs 3`

`FAIL: 43 gated metrics: 1 regressed, 0 missing, 20 improved, 0 new, 22 ok`. The one regression
was noise:

- `rail-live-large` `live.cpu_percent_of_one_core` 6.01% against 4.685%. Its six runs (with the
  confirmation) spread 4.22–6.40%, and every work metric of the same runs was flat: group renders
  20.38/s, tick apply 0.026 ms, tick draw 0.697 ms, memory 39.25 MiB. `focus-live-large`, which
  draws the same rail and more, passed its CPU. A 5-run re-check of both live suites straight
  after: **PASS**, `rail-live-large` 4.68% against 4.685%, `focus-live-large` 4.68% against 5.07%.

Per suite (verdicts of the gated metrics):

| Suite | Verdicts |
|---|---|
| rail-startup-normal | first frame and loaded improved (−10.5%), memory ok |
| rail-startup-large | all ok |
| focus-startup-large | first frame improved (−10.4%), the rest ok |
| rail-live-large | CPU flagged then cleared (above); renders, apply, draw, memory ok |
| rail-idle-reduced | ok (idle CPU under 1%) |
| rail-idle-pulsing | ok: 0 group renders/s, 15 presents/s |
| focus-live-large | tick draw improved (−13%), the rest ok |
| all-surfaces | ok |
| board | 10 of 11 improved (−14% to −37%), memory ok |
| diff | 5 improved (−17% to −33%), 2 ok |
| rail-drag | ok |
| focus-typing-mock | `ui_read_to_presented` p50 improved, 1.132 against 1.527 ms (−26%) |
| focus-smoke-mock | ok |

**Trunk's taskbar badge on the rail-live tick:** not visible. `count_badge` runs on every batch;
rail tick apply is 0.020–0.032 ms across runs, and it was equally invisible in the stage-006 A/B.

### Locked in

`board` was re-seeded with 10 runs in this window (it was left out of the earlier lock-in because
that session was loaded): first frame 402.9 → 355.4 ms, redraw breakdown −18 to −27%, tasks
changed −17%, the board-only retarget −31%, memory 42.45 → 39.4 MiB. The trunk-seeded `diff`
and `focus-typing-mock` suites also improved, but they are left for their owners to lock in: this
branch has no same-session A/B of them. The likely cause is the same, no 240 Hz frame callbacks
competing with the measured draws.

`grid-live-large` is not on trunk (it lives on an unlanded branch), so it was not seeded.

### Isolated re-baseline (README order R3, R1, R4, R2)

One private server at a time, under the guards. `gpui-live-snapshot.ps1` ran before and after
every step, and every `-Compare` exited 0 (it listed only the live Keitora's and herdr's own
writes, which are reported, not failed). Every run reported the expected live server PID. Fresh
temp config and data folders were used for each run, the real Keitora home was read-only, and
snapshots stay under `%TEMP%`. Commit `84ba4f8`.

| Step | Result |
|---|---|
| R3 stock 0.9.5 frames, 3 runs | `echo_nowrap` p50 24.02 ms, p95 31.30 ms (median of 23.66, 24.64, 24.02); `teardown.ok` each time; `gpui/results/raw/perf-typing-stock-isolated.json` (local, not committed) |
| R1 keitora-herdr typing, 10 runs (gated) | `ui_read_to_presented` p50 **1.410 ms**, `stdin_to_echo_frame` p50 **0.282 ms** seeded |
| R4 keitora-herdr typing, 3 × 500 keys | `stdin_to_echo_frame` p50 0.358 / p95 0.777 ms, `t0_to_painted` p50 3.14 ms, no keys dropped; `gpui/results/raw/perf-focus-typing-keitora-herdr.json` (local, not committed) |
| R2 live smoke | pass: `steps_ok`, `clean`, `live_accounting.untouched`; 38 live panes before and after |

Comparison (reported, not gated): echo p50/p95 24.02 / 31.30 ms on stock against 0.358 / 0.777
ms on keitora-herdr. Estimated keystroke to painted: stock echo p50 plus the mock
`ui_read_to_presented` baseline is ~25.6 ms, against keitora-herdr's measured `t0_to_painted`
p50 of 3.14 ms. The R1 baselines name their source as `a8d0e031-dirty`: the only uncommitted
change then was this file.
