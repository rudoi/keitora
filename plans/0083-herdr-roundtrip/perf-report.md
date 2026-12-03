# herdr round trip: performance report

**Setup:**
- Windows 11, 32 logical CPUs; herdr 0.9.5 (protocol 22).
- Measured with the GPUI spike's high-resolution injector: 500 keys × 5 runs per configuration, `[a-z0-9]`
  keys at a 50 ms base interval plus a seeded 0–16 ms offset each.
- The machine was quiet for every run.
- All results are in `spikes/gpui-term/results/perf/`; raw traces were kept locally and not committed.
- Every isolated run passed every guard in the safety protocol. The live server (identified by its marker
  PID and start time) never changed, and no isolated process outlived its Job.

**Definitions:**
- **Echo frame:** the first Frame showing the typed glyph.
- **Cursor frame:** the first Frame with the cursor past that glyph.
- Times are from stdin write to frame read, p50/p95 in ms.

## The answer in one line

The keystroke itself takes **under 0.4 ms** to get through herdr, ConPTY and back. Nearly all the rest
is **waiting for herdr's 16 ms render gate**:
- Other busy panes on the same server keep restarting that gate.
- Each keystroke also restarts it, by forcing a render whose result is identical and gets skipped.
- Windows rounds herdr's sleeps up to the 15.6 ms timer tick.

Three small herdr patches cut the live-like echo from **23 / 31 ms to 0.9 / 1.2 ms**.

## 1. Breakdown of the round trip (QPC traces from client and server)

Every key in these runs was traced at both ends and joined.

| Hop | B′ idle | B′ loaded, slow mode | C3 loaded |
|---|---|---|---|
| client → server read | 0.05 / 0.07 | <0.17 | 0.05 / 0.08 |
| server input handling | 0.02 / 0.04 | <0.17 | 0.02 / 0.03 |
| PTY write | 0.05 / 0.08 | <0.17 | 0.05 / 0.07 |
| **ConPTY echo** | 0.06 / 0.09 | <0.17 | 0.06 / 0.09 |
| **render gate wait** | 0.79 / **29.6** | **20.6 / 30.3** | 0.67 / 1.04 |
| render → queued → written | ~0.04 / 0.12 | <0.17 | ~0.04 / 0.14 |
| server → client read | 0.04 / 0.07 | <0.17 | 0.04 / 0.07 |
| **total** | 1.06 / 30.1 | 20.8 / 30.8 | **0.90 / 1.30** |

- **ConPTY is not the problem.** A bare ConPTY echo, with no herdr, takes 0.088 / 0.140 ms with
  Windows' ConPTY and 0.075 / 0.121 ms with herdr's bundled one. That matches ConPTY's hop inside herdr.
- **The CLI control process and the pipes cost almost nothing.** Every non-gate hop is under 0.2 ms at
  p95. Talking to herdr's socket directly instead of through its CLI would not be worth it.
- **One more detail:** herdr's bundled ConPTY wraps each echoed character in cursor-position sequences
  (`\e[2;2Hl\e[2;3H`), while Windows' ConPTY sends only the character.

## 2. Why the render gate costs so much (confirmed by experiment)

1. **H1, input uses up the render slot (confirmed).** Stock herdr counts every `terminal session control`
   input as a full-render change. The render it triggers matches the last frame and is skipped, but it
   still restarts the 16 ms gate, and it runs once for every attached client: 2 skipped renders per key
   in our runs, 1 with the H1 fix, 0 with C3. Fixing it alone (C1) improves the median but not the tail
   (C1 loaded: 0.9 / 28.0).
2. **H2, control clients never get the "interactive input" allowance (confirmed).** herdr already has a
   fast path that allows 16 renders per 16 ms for output arriving within 32 ms of input. Only its own
   shell client turns it on. Turning it on for control clients (C2) removes the tail: C2 loaded is
   1.0 / 1.4.
3. **H3, timer rounding (confirmed, and it matters even with a 1 ms system timer).** The global timer
   resolution showed 1 ms during every run, because another process had raised it. But on Windows 10
   2004 and later, a process that doesn't ask for a finer timer still sleeps on ~15.6 ms ticks. herdr's
   "16 ms" gate therefore lasts up to ~31 ms. `timeBeginPeriod(1)` plus opting out of power-throttling
   timer resolution (in C3, C4 and C5) brings the cursor frame from ~28–29 ms down to ~22 ms. Paired
   with H1 (C4) it also takes most of the echo tail away even without H2: idle 0.7 / 1.1, loaded
   0.7 / 4.0.
4. **H4, the cursor hold delays only the cursor (confirmed).** In C3 the echo frame arrives within
   1 ms, but the cursor frame arrives at ~22 ms: the 20 ms Windows cursor-hold plus one timer slice. At
   a line wrap (a "jump") the cursor arrives at ~98 ms because of the 100 ms hold. The glyph is never
   delayed.
5. **H5, harness timing (ruled out).** The spike's old GPUI-timer injector and the new high-resolution
   one gave the same live numbers (34.0 against 35.6 ms p50), and tick-phase quartiles were flat. The
   33 ms was not caused by how the spike timed its keys.

## 3. Results by configuration

### Live and idle isolated servers

| Config | echo p50/p95 | cursor p50/p95 | server CPU (% of one core) |
|---|---|---|---|
| L, live server (twice, alternated with B) | 34.5 / 45.8, 34.2 / 45.7 | same as echo | — |
| B, stock, isolated, idle | 0.8 / 28.6 | 27.9 / 49.5 | 9.3 |
| B′, patched binary with flags off | 1.0 / 28.5 | 28.0 / 49.5 | 10.0 |
| C1, H1 fix | 0.8 / 28.3 | 29.0 / 48.8 | 8.8 |
| C2, H2 fix | 0.9 / 1.8 | 29.3 / 36.4 | 11.5 |
| C4, H1 + H3 | 0.7 / 1.1 | 22.1 / 23.1 | 9.1 |
| C5, H2 + H3 | 1.4 / 1.8 | 22.2 / 23.2 | 10.6 |
| **C3, H1 + H2 + H3** | **0.7 / 1.0** | **22.1 / 23.1** | 9.1 |

The stock binary and the patched binary with its flags off measure the same (B vs B′), so the patched
build's numbers come from the patches, not from a different build.

### Loaded isolated servers

These use 3 isolated busy panes at an agent-like output rate, or 6 where noted.

| Config | echo p50/p95 | cursor p50/p95 | server CPU (% of one core) |
|---|---|---|---|
| B-loaded, stock | 23.4 / 31.2 | 28.1 / 49.7 | 8.8 |
| B′-loaded | 23.2 / 31.4 | 28.2 / 49.7 | 8.8 |
| C1-loaded | 0.9 / 28.0 | 28.9 / 49.0 | 8.9 |
| C2-loaded | 1.0 / 1.4 | 29.6 / 36.7 | 9.3 |
| C4-loaded | 0.7 / 4.0 | 22.1 / 27.0 | 9.1 |
| **C3-loaded** | **0.9 / 1.2** | **22.3 / 23.3** | 8.9 |
| B-loaded6, stock, fast mode | 0.8 / 28.4 | 28.1 / 49.4 | 12.2 |
| C3-loaded6 | 1.8 / 2.2 | 23.2 / 24.3 | 11.2 |

### Stock herdr has two modes under load

- **What happened:** each freshly started loaded stock server settled into either a slow mode (echo
  ~21–24 ms) or a fast mode (~1.3 ms) and stayed there for every repeat. Three of five 3-pane servers
  were slow, and the 6-pane one was fast.
- **What it means:** whether a key waits depends on how keystrokes happen to line up with the gate
  restarts from other panes.
- **Tracing doesn't decide the mode.** The mode appeared whether or not tracing was on.
- **The live server is plainly in the slow mode:** 34 ms, where the isolated slow mode was ~23 ms. The
  live server carries more and burstier panes, and 14 Controllers.
- **The patched configurations (C2, C3) never entered the slow mode.**

### CPU

The interactive allowance (H2) costs about 1.5–2 points of one core while typing on an idle server
(C2 11.5% against B 9.3%). C3 sits at B's level, because with H1 the extra renders replace the wasted
ones. Under load the differences are within noise.

## 4. What Keitora's users actually see

Both columns are measured: L-after on the live server, and C3-loaded-after on an isolated patched server
with 3 busy panes. Each is 500 keys × 3, taken after the measurement-path cleanup.

| Keystroke → glyph painted, GPUI spike | Today (live, slow mode) | With C3 |
|---|---|---|
| p50 | **40.8 ms** (34.1 herdr + 6.6 UI) | **7.75 ms** (1.1 herdr + 6.6 UI) |
| p95 | **53.3 ms** | **9.73 ms** |
| UI hop alone (frame read → painted) | 6.59 / 8.49 | 6.59 / 8.45 |
| Cursor follows (cursor frame) | ~34 ms | ~22 ms (cursor hold) |

- **The UI hop is paint and vsync, not measurement overhead.** It stayed at ~6.6 ms p50 after the per-frame
  key matching was moved off the hot path.
- **With herdr fixed, the UI becomes the main cost.** The GPUI
spike's earlier finding still holds: Keitora's webview latency is unknown until its probe numbers are
collected, but herdr no longer hides the difference between UIs.

## 5. Recommendations

1. **Offer H1 + H2 + H3 to herdr upstream** (Apache-2.0; patches in `perf/herdr-patches/`). They're
   small, reuse herdr's own mechanisms, and don't change behaviour for shell clients:
   - H1: return `scroll_changed` instead of `true` for control-client input.
   - H2: call `note_interactive_input` for panes attached to the controlled terminal.
   - H3: on Windows, `timeBeginPeriod(1)` plus opting out of power-throttling timer resolution.

   Split them as H1+H2 (render gate) and H3 (Windows timers), so each can be reviewed alone.
2. **Don't ship a patched herdr from Keitora yet.** Keitora installs herdr through its dependency
   setup, and a fork would bring upgrade, signing and support costs. Wait for upstream, or decide that
   deliberately later. That decision is yours.
3. **Next follow-up: the cursor hold.** With the gate fixed, the cursor's ~20 ms trailing and the 100 ms
   hold at line wraps become the most visible lag left. A "printable text on the same row settles at
   once" fast path was designed (see the plan) but held back, because its flicker risk needs a visual
   check. Measuring it is cheap now that this harness exists.
4. **Keitora client:** no changes needed for latency. Its bridge already writes and flushes each line.
   Optional: write keystrokes into herdr's socket directly, which saves well under 0.2 ms and isn't
   worth the protocol coupling.

## 6. How the measurements were kept honest

- The injector's timing was verified: it woke 0.30 ms late at p50 and 0.53 ms at p95, and keys reached
  stdin within 0.08 ms. Tick-phase bins were flat.
- L and B were alternated within one session.
- B′ (the patched build with every flag off) matched stock B.
- Per-key client and server traces are joined on the machine-wide QPC clock; 492 of 500 keys joined,
  and the 8 left out are wrap keys.
- The load panes are time-bounded, because Ctrl+C couldn't stop a `for /l` loop.
- Known caveats:
  - Isolated load is synthetic, so absolute live numbers can differ. The live 34 ms is worse than any
    isolated stock run.
  - CPU covers whole runs, setup included.
  - `frame_queued` is sometimes logged after the write (an ordering quirk in the trace), so the
    analyser anchors on the render instead.
