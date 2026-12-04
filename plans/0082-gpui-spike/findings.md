# GPUI spike: findings

All runs used release builds on Windows 11 (32 logical CPUs, an RTX 4090 GPU, herdr 0.9.5, `gpui-kit`
0.11.0) on a quiet machine. Each run ended with 0 Scratch panes left. The raw, scrubbed numbers are in
`spikes/gpui-term/results/*.json`.

## Summary against the D9 guidance

| Metric | Guidance | Spike | Verdict |
|---|---|---|---|
| Memory | ≤ 50% of Keitora | idle 31.3 MB private working set / 103.6 MB commit (4 panes); Keitora 205.9 / 513.3 MB (14 Controllers). That's **15% / 20%**. | Met, with caveats |
| Cold start | < 500 ms excluding pane creation | launch → window's first frame **~695 ms**; launch → first painted Frame 960 ms | Missed |
| Keystroke latency | ≥ 20% better than Keitora | key → painted p50 **40.7** / p95 52.8 ms, of which herdr is 33.1 ms | Undetermined: Keitora's probe numbers are owed |
| Burst | no paint gap > 100 ms | worst gap **42.6 ms** | Met |
| Pane switch | feels instant | idle p50 **6.7** / max 8.8 ms; under a replayed burst p50 6.4 / max 11.2 ms | Met |

## Keystroke latency by hop

500 keys at 20 per second, 5 repeats pooled (2,500 keys). No keys were dropped, no echo went unpainted,
and no repeat was flagged. Times are in ms.

| Hop | Keitora counterpart | Idle p50 / p95 / p99 | Under load p50 / p95 / p99 |
|---|---|---|---|
| injected → stdin written | `t0_to_stdin` | 0.03 / 0.05 / 0.07 | 0.03 / 0.05 / 0.07 |
| stdin → first Frame (**herdr**) | `stdin_to_first_frame` | 33.1 / 44.6 / 47.6 | 33.9 / 45.3 / 47.2 |
| injected → Frame received | `t0_to_frame_received` | 33.1 / 44.6 / 47.6 | 33.9 / 45.4 / 47.2 |
| injected → applied to the model | `t0_to_write_done` | 33.2 / 44.8 / 47.7 | 34.1 / 45.5 / 47.6 |
| Frame read → painted | spike only | 7.5 / 9.7 / 10.2 | 7.0 / 9.0 / 9.6 |
| **injected → painted** | spike only | **40.7 / 52.8 / 55.0** | **41.0 / 52.8 / 55.0** |

- **herdr dominates.** herdr's round trip is about 81% of the p50, and Keitora pays the same cost. That
  leaves about 8 ms the UI can influence, part of which is waiting for vsync: the `on_next_frame` stamp
  includes up to one vsync.
- **Load doesn't change the UI hop.** With a recorded burst replayed in-process into the 3 hidden panes,
  the UI hop didn't get worse.
- **A misleading floor under load.** Under load the minimum of `stdin_to_first_frame` drops toward 0,
  because a replayed Frame can land just after a keystroke. The honest floor there is
  `t0_to_echo_frame` (22.6 ms).
- **The two apps stop the clock at different points.** Keitora's probe stops at xterm's `write`
  callback, not at paint. The fair comparison is Keitora's (`t0_to_write_done` − `stdin_to_first_frame`)
  against the spike's ~0.2 ms + 7.5 ms.
- **Keitora's numbers are still owed.** To collect them, quit Keitora with **"Quit (sessions keep
  running)"**, restart it with `KEITORA_LATENCY_PROBE=1`, type into a plain shell Session, then read the
  `latency-probe` lines from its log.

## Burst and switch (absolute; no Keitora counterpart)

Each burst writes 1 MB into each of 4 panes; 3 repeats.

| Run | Total | Max paint gap | Visible paints | Status guard |
|---|---|---|---|---|
| 1 | 756.9 ms | 42.6 ms | 22 | 62 ms |
| 2 | 736.4 ms | 38.0 ms | 22 | 71 ms |
| 3 | 746.8 ms | 42.2 ms | 21 | 62 ms |

- herdr merges screen updates, so 1 MB reaches the visible pane as just 23 Frames (67 KB).
- The status guard never tripped. It took 62–71 ms against its 1 s limit, so the installed Keitora never
  saw the server as slow.
- The switch test ran 50 switches through the Ctrl+1..4 actions. p95 was 8.4 ms idle and 8.3 ms under
  replay, effectively one frame.

## Cold start (release build, median of 5 runs)

| Point | Time |
|---|---|
| OS process creation → `main` | 211 ms (281, 214, 201, 211, 198) |
| herdr server check done | ~316 ms after `main` |
| startup sweep done | ~437 ms after `main` |
| window's first frame | 484 ms after `main` |
| panes 1–4 created | 630 / 652 / 675 / 695 ms after `main` |
| first Frame read / first painted | 742 / 749 ms after `main` |
| **launch → first painted Frame** | **960 ms** (1014, 1003, 956, 960, 921) |

- **Why it missed:** two herdr CLI calls, the server check and the leftover-pane sweep, run
  synchronously before the window opens. GPUI's own startup isn't separated from the status call within
  the first 316 ms.
- **Launch → `main` is ~211 ms in both debug and release builds,** so it isn't a debug-build artefact.
- There's no Keitora cold-start number, because measuring one would mean restarting the live app.

## Memory

Each figure sums private working set and commit charge over the app's process tree, excluding every herdr
server process and its subtree.

| | Private working set | Commit | Controllers |
|---|---|---|---|
| Spike, idle (10/20/30 s, identical) | 31.3 MB | 103.6 MB | 4 |
| Spike, burst peak | 38.1 MB | 110.6 MB | 4 |
| Spike, ~0.5 s after the last burst | 36.0 MB | 108.5 MB | 4 |
| Keitora installed (median of 3, 10 s apart) | 205.9 MB | 513.3 MB | 14 |
| Keitora per Controller | 14.7 MB | 36.7 MB | |
| Spike per Controller | 7.8 MB | 25.9 MB | |

- **Breakdown:**
  - Keitora's WebView2 helpers account for 173.5 / 426.8 MB, 84% of its working set.
  - `keitora-app.exe` itself is 27.7 / 41.7 MB.
  - The spike's `gpui-term.exe` alone is 21.0 / 89.3 MB.
- **Caveats:**
  - Keitora's mounted Session count couldn't be read without touching its state, so its Controller count
    stands in for it.
  - Most of Keitora's memory is WebView2, a fixed cost rather than a per-Session one.
  - Keitora also runs its Rail, board and background engines.
  - GPU memory isn't captured on either side.
  - The "after burst" sample was taken ~0.5 s after the burst, not 10 s, because workload runs exit when
    they finish.

## Binary size and build times

| Item | Spike |
|---|---|
| Release exe | 21.2 MB (installed `keitora-app.exe` is 34.6 MB, plus the WebView2 runtime) |
| Clean release build (`-j 4`, HLSL compiled with fxc) | 211 s |
| Incremental release build, one app file touched | 5.6 s |
| First debug build including GPUI | ~104 s |
| Incremental debug build after a UI change | 4.6 s |
| Incremental debug build after a core change | ~6 s |

The root `cargo test --workspace` is unaffected: 3,043 tests, 0 failed.

## Friction digest (from `spikes/gpui-term/FRICTION.md`)

1. **Learning GPUI dominated the effort.** Answers came from reading GPUI's source, not its docs. The
   whole app hit only two compile errors.
2. **Some terminal keys get captured.** The window root installed by gpui-kit binds Tab, Shift+Tab and
   Ctrl+C. A terminal has to rebind them in a deeper key context before the shell can see them.
3. **Printable keys arrive twice on Windows,** as a KeyDown and as a `WM_CHAR`, unless text goes only
   through `EntityInputHandler`.
4. **Inactive windows are throttled to ~30 fps,** and this isn't documented.
5. **`on_next_frame` fires at the start of the next frame,** not after present.
6. **The edit loop is slow:** 4.6–6 s rebuilds, and a restart loses state, against Vite's sub-second
   hot reload.
7. **`EntityInputHandler` needs eight methods** for what is essentially "commit text here".
8. **Release builds need `fxc`,** which wasn't on `PATH`. Set `GPUI_FXC_PATH`.

**Better than React:**
- The custom `Element` is small.
- The grid stays aligned for free (`force_width`).
- No IPC or serialisation between a Frame and the paint.
- A burst costs one UI update.
- gpui-component's `Sidebar` worked out of the box.

## Surprises

- herdr sets the latency floor: about 33 of the 41 ms.
- Bursts are cheap by construction, because herdr merges screen updates.
- Typing under load was no slower than idle.
- The GPUI process alone is smaller than Keitora's Rust host process (21.0 vs 27.7 MB).
- The cold-start miss is mundane: synchronous setup calls run before the window opens.
- On Windows every Controller brings its own conhost, on both sides.

## Recommendation: more data, leaning no-go on a full port for latency alone

- **Memory is a large win** (15–20% of Keitora), but almost all of it comes from dropping WebView2.
- **Latency, the main motivation, is ~81% herdr.** A native UI only wins if Keitora's webview hops cost
  well over the ~8 ms the spike spends, and that's unproven until Keitora's probe numbers exist.
- **GPUI's costs are real:** knowledge that lives in source rather than docs, a slower edit loop, and
  every surface rebuilt from scratch.
- **Decision rule once Keitora's probe numbers exist:** if its UI share (`t0_to_write_done` −
  `stdin_to_first_frame`) is above ~10 ms at p50, or its p95 tail is long, a native terminal pane is
  worth it. Otherwise the memory win alone doesn't pay for a rewrite.

## Next steps

1. Collect Keitora's latency-probe numbers, using the restart method above.
2. Measure a Keitora cold start outside the live instance.
3. Run a like-for-like memory comparison with exactly 4 Sessions, adding per-process GPU memory on both
   sides.
4. Move the server check and sweep off the window's critical path, then measure cold start again.
5. If those numbers favour GPUI, port more surfaces (Rail, board) to check whether the ergonomics hold up.
6. Consider macOS only if Windows says go.
