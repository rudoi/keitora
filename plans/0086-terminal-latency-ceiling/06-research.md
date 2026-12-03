# 0086 / 06 — R1: stock herdr slow-key share (research, optional)

Part of `plans/0086-terminal-latency-ceiling.md`.

**R1 is optional and is not on the critical path.** Nothing in S0 to S5 waits for it, and no S0 gate
depends on it: option C bypasses the render gate this research is about
([01](01-prototype.md), [02](02-fork-stream-mode.md)). It matters only in two cases: the S0 latency gate
fails and the plan falls back to option B, or the user later wants the upstream PRs (H1+H2 and H3, see
[05](05-distribution.md)). Run it only when the machine is quiet and someone has spare time. It uses the
`stream-probe` client built in S0 ([01](01-prototype.md)), so it **cannot start before that client
exists** (the `latency --transport frames` mode and the `--cadence` option).

**Labels:** **[V]** = verified in code, with file:line; **[I]** = inference; **[M]** = measured. herdr
paths are relative to the fork at `D:/repos/keitora-herdr` (v0.9.5 plus the perf commits); spike paths
start with `spikes/gpui-term/`.

## Question

What sets stock herdr's slow-key share, meaning the fraction of keystrokes whose echo takes 21–25 ms
instead of about 1 ms? Concretely: how much of the share comes from (a) a hidden-only render attempt
that restarts the render gate, (b) the previous key's cursor-hold render, and (c) how many clients can
see which panes.

## Early findings (from the earlier QPC traces, [M])

- **The "bimodal servers" were a statistic flipping, not two states.** Every stock run mixes fast keys
  (about 1 ms) and slow keys (21–25 ms). Slow share: Bpt 29%, BptL 27%, BptL2 70%, C1t 26%. The p50 flips
  at 50%, so **report the slow share, not the median.**
- **The input/echo race theory is falsified.** The echo reaches the server about 0.10 ms after input, and
  no render falls in between.
- **The previous key's cursor render.** For 80–96% of the slow keys that have a render shortly before
  their echo, that render is the *previous* key's cursor frame. The Windows cursor hold fires about
  28–50 ms after a key, restarts the shared gate, and delays the next glyph. So the cursor hold (H4)
  delays glyphs too, and the hit rate depends on the gap between keys.
- **Untraced gate stamps in BptL2.** 204 slow keys there had no traced render in the previous 16 ms. The
  retained path is ruled out (disabled while a control client is attached). Hidden-only renders are the
  suspect.
- Every render fans out to the 4 attached clients one after another.

## Mechanism under test (from the code)

**Hypothesis H6 (new, [I] until R1-a runs).** A render attempt whose changed panes are visible to no
render target is classified `hidden_only` and skips the render, but is still recorded as an attempt:
`self.app.record_render_attempt(now, !hidden_only)` (`src/server/headless.rs:599`), which sets
`last_render_at = Some(now)` even when `presentation` is false (`src/app/runtime.rs:90-95`) [V]. The next
echo is gated by `can_render_now`, which compares `now` with `last_render_at` against
`MIN_RENDER_INTERVAL` (16 ms; `src/app/runtime.rs:74-79`) [V]. So a hidden pane's output (a load pane no
client shows) can restart the gate and delay the next echo by up to 16 ms, **and the render it delayed
was never drawn**. That would explain slow keys with no traced render in the previous 16 ms (the
BptL2 puzzle). It also predicts the effect scales with hidden-pane output rate, not with key cadence.

**Already-traced events (no code change needed).** `perf_flags::trace` (`src/perf_flags.rs:76`, file via
`KEITORA_PERF_TRACE=<path>`) writes these, in QPC ticks: `pty_read` (`src/pty/actor.rs:252`, pane id,
bytes), `pty_write` (`:327`), `input_read` (`src/server/client_transport.rs:1075`, client id),
`input` (`src/server/headless.rs:2101`, terminal id), `render` (`src/server/headless/render.rs:884, 891`;
`extra` 1 means the frame was skipped as identical, 0 means built), `frame_queued` (`render.rs:1006`)
and `frame_written` (`client_transport.rs:964`). `HERDR_RENDER_PROF` (server env) adds the counters
`render.attempt`, `render.attempt.pty_dirty`, `render.skipped.hidden_sources`, `retained_surface.invoke`
and `full_render.invoke` (`src/server/headless.rs:552-598`) [V].

## Setup shared by all experiments

- **Binary.** The fork's `keitora` branch, built per [01](01-prototype.md) (tasklist check, `-j 4`).
  Stock behaviour for R1 means **no `KEITORA_PERF_INPUT_RENDER`, `KEITORA_PERF_INTERACTIVE` or
  `KEITORA_PERF_TIMER`**; only `KEITORA_PERF_TRACE=<path under the isolated home>` and
  `HERDR_RENDER_PROF` are set. R1-a needs one extra scratch build (below).
- **Server and client.** Only through `probe isolated-run ... --server-env K=V ... -- stream-probe
  latency --transport frames ...` under the binding isolation protocol
  (`plans/0083-herdr-roundtrip.md`, Safety). Never the live server.
- **Load.** `--load-panes 6` unless stated, each running the S0 `bursty_load_cmd`.
- **Keys and cadence.** 500 keys per run from `workload::typing_keys`, 3 runs per cell. The cadence is
  set by the `--cadence` option. S0 defines `fixed50` and `human`; R1 requires the option to be
  generalised to `fixed<ms>` (any integer gap in ms, built like `inject::schedule`,
  `spikes/gpui-term/core/src/inject.rs:31`, with the same 0–16 ms seeded offset). Make that change in
  `stream-probe` first (unit-tested like the S0 cadence functions).
- **Definitions.** A key is **slow** when its echo latency (`t_out - t_in`, as in 01) exceeds **10 ms**
  (fast keys sit near 1 ms, slow ones at 21–25 ms; the threshold sits in the empty gap). **Slow share** =
  slow keys / echoed keys. **Cursor-render-before** = a `render` event with `extra` 0 on the typed
  pane's terminal within the 16 ms before the key's `input_read`, whose `frame_written` follows the
  *previous* key. Report n, slow share, and the p50/p95 of the slow keys, per run, plus the pooled
  value. Dropped (never echoed) keys are counted separately, never as fast.
- **Scrub** every committed result (`Scrubber`, `core/src/text.rs`) into
  `spikes/gpui-term/results/perf/`; raw traces stay in `results/raw/` (gitignored).

## Experiments

### R1-a: trace and ablate the hidden-only path (tests H6)

- **Change.** A scratch branch `keitora-r1` off `keitora`, never merged or pushed. One new server switch
  `KEITORA_PERF_HIDDEN_NO_GATE=1` (the `KEITORA_PERF_` prefix is required by `--server-env`, see 01),
  read in `src/perf_flags.rs`. In `src/server/headless.rs` line ~599, when the switch is set and
  `hidden_only` is true, skip the `record_render_attempt` call (so a render that was never drawn does
  not move `last_render_at`). Add one trace event `hidden_attempt` (pane count in `extra`) at the
  `render.skipped.hidden_sources` branch (line 589). No other behaviour changes.
- **Measure.** Same cell, with the switch off and on, **same seed and load**: slow share per run;
  count of `hidden_attempt` events in the 16 ms before each slow key (the *hidden-before* count);
  `render.attempt.pty_dirty` and `render.skipped.hidden_sources` counters from `HERDR_RENDER_PROF`.
  Cell: 6 load panes, none attached to any client (all hidden), `--cadence human`.
- **Reading.** Slow share drops by at least 10 percentage points (pooled, and in at least 2 of 3 runs)
  with the switch on, and slow keys with no traced render before them fall to near 0: **H6 is the cause
  of the untraced stamps**, and the fix (do not stamp the gate on a hidden-only attempt) is a candidate
  third upstream patch, to be proposed with H1+H2 ([05](05-distribution.md)). Slow share unchanged
  within 5 points: H6 is **not** a significant cause; the remaining candidates are R1-b and R1-c.
  `hidden_attempt` events precede slow keys much more often than fast ones in the switch-off runs but
  the switch changes nothing: they are correlated but not causal (the gate is stamped elsewhere);
  record it and look at `render.attempt` callers.

### R1-b: cadence sweep (tests the cursor-hold dependence)

- **Change.** None to the server. `stream-probe` cadence only.
- **Measure.** Slow share and *cursor-render-before* share for `--cadence fixed20, fixed35, fixed50,
  fixed80, fixed120` and `human`, at 0 load panes (isolates the cursor hold) and at 6 load panes.
  3 runs of 500 keys each per cell, stock flags.
- **Reading.** At 0 load panes, a slow share that peaks where the key gap is close to the cursor-hold
  delay (about 28–50 ms; the hold itself is `CURSOR_POSITION_SETTLE_ENABLED`, `src/pane/terminal.rs:45`,
  20 ms for small steps up to 100 ms for jumps [V]) and is near 0 for gaps well above 100 ms:
  **the cursor hold is the cause**, and the earlier hit rate was a cadence artefact of the 50 ms
  injector (this is the synthetic-cadence-bias risk in the proposal). A share flat across cadences
  at 0 load: the cursor hold is not the driver; look at R1-c. A share that rises only with load panes:
  load-driven (R1-a).

### R1-c: visibility sweep (which panes a client can see)

- **Change.** None to the server. `stream-probe` creates the load panes and, per cell, attaches
  `Controller::spawn` clients (`core/src/control.rs:271`) to a chosen number of the **load** panes'
  terminals, so those panes become visible to a render target. The typed pane is always attached.
- **Measure.** Cells V0, V1, V3, V6 = 0, 1, 3, 6 load panes attached (6 load panes always running),
  `--cadence human`, stock flags, plus `HERDR_RENDER_PROF`: slow share, `render.attempt.pty_dirty`,
  `render.skipped.hidden_sources`, `full_render.invoke` per second, and the number of `frame_written`
  events per key (fan-out; the early finding was 4 attached clients).
- **Reading.** Slow share falling from V0 to V6 means hidden panes cause slow keys (consistent with H6);
  rising means each extra attached client multiplies per-render work and gate stamps (fan-out cost); flat
  means visibility is not a factor and the share is set by cadence (R1-b). Record frame writes per key:
  more than 1 per key per attached client means the gate is being re-armed by traffic the typed pane did
  not cause.

## What R1 produces

- one scrubbed JSON per cell in `spikes/gpui-term/results/perf/` (`R1a-...`, `R1b-...`, `R1c-...`)
- a findings section appended to this file, headed *R1 findings*, with the slow-share tables and one
  line per experiment that says which reading applied
- if H6 is confirmed: a one-paragraph patch description (what, why, measured effect) for
  [05](05-distribution.md); no change to `keitora` or any pushed branch

## Out of scope

R1 does not change option C, the S0 gate, or any production design. It does not run against the live
server, and it never pushes the scratch branch.
