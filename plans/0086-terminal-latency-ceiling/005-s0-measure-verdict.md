# 005 — S0: measurement matrix, findings, engine verdict, go/no-go

**Sequential. This stage ends in the S0 gate.** After 004. Rules: `000-prompt.md`; the safety protocol
applies to every run here.

## Goal

Run the full S0 plan, record the numbers and the engine verdict, and decide go or no-go for everything
after it. No new code except fixes found by running.

## Prerequisites

- 004 committed. Machine quiet (tasklist check) **for every run**; latency numbers taken on a loaded
  machine are not valid: if the machine is busy, wait, do not run.
- The live herdr server is up and identified (the probe records it); do not touch it.

## Implementation (the runs)

Follow `01-prototype.md` and take, in this order:
1. **Recordings** (3 workloads at 80x24, C build with `KEITORA_PERF_STREAM_GRID`, no latency taken in the
   same run): `shell-typing`, `tui-repaint`, `agent-burst`. Then `parity` with the `ghostty` feature:
   ghostty-vt must equal the reference at every quiescent point (else the recording is faulty: redo), then
   alacritty against the reference. Apply the verdict rule literally (any visible-cell or cursor
   difference at any non-`mid_sync` quiescent point of any workload picks ghostty-vt (b); otherwise
   alacritty (a)). List every divergence with its fields. Fewer than 3 workloads is not a verdict.
2. **Latency matrix** (grid log **off**): cells B6, C6, B3, C3 and C6-n (extra clients 0, 5, 11), 5 runs
   each, as the table in "Latency gate and matrix"; server CPU typing minus idle for B6 and C6; the C6
   stage split.
3. **Snapshot cost:** the four cells (80x24 and 200x60, idle and loaded), 200 requests each. (Revision,
   proposal Decisions item 3: re-measured with the 500-row window at 80x24, 200x60 and the portrait
   120x150, plus the 500-row chunk cell at 200x60; see `01-prototype.md`, "Snapshot cost".)
4. **Scrub and commit results:** scrubbed JSON per cell and per workload summary under
   `spikes/gpui-term/results/perf/`; raw streams stay local in `results/raw/streams/`.
5. **Findings:** append *S0 findings* to `plans/0086-terminal-latency-ceiling/01-prototype.md` using the
   template there (fill the fields; do not edit the rest of that file), including the stated assumptions
   (loopback stands in for the pipe, Snapshot cost is a lower bound, resize/reflow not exercised, results
   specific to the recorded Windows build). Add a one-line status of the gate to
   `plans/0086-terminal-latency-ceiling.md` under Work plan only if it is already worded to take it;
   otherwise leave that file alone.

### Mode passthrough check (added after the 0085b live findings)

Frames clients never see `?1049h` or `?1000h` from a shell. The S0 recordings already show ConPTY passes
`?1049h`/`?1049l` into herdr's raw bytes (tui-repaint: 1 each). Add one short workload,
`workloads/modes.ps1`, that writes, with pauses in between: `?1000h ?1006h` (mouse, SGR), `?1002h`, `?2004h`
(bracketed paste), an OSC 8 hyperlink (`ESC ] 8 ; ; https://example.com ESC \ text ESC ] 8 ; ; ESC \`),
`?1h` (app cursor), `?1007h`, and then every reset. Record it with `stream-probe record` on an isolated
fork server and report, for each sequence, how many times it appears in the raw stream compared with how
many the script wrote. Also report whether alacritty's replayed model ends with each mode set at the
matching quiet point. A sequence missing from the raw stream means ConPTY drops it, and the stage 013
scroll routing then needs a fallback. Put the table in the findings. It doesn't affect the go/no-go
gate.

## Validation

- Every run's report has empty `live_identity_changes`, `live_leaks`, `shared_state_changes`; each run
  is followed by `tasklist` showing nothing left behind. `git status` shows no raw files staged.
- `grep` the committed results for the Windows username and any user path: none.
- `cargo test -p gpui-term-core -j 4` (from `spikes/gpui-term`) still passes.
- The findings contain: latency table (n, p50, p95, p99, max for B6, C6, B3, C3, C6-n), gate pass/fail
  with numbers, server CPU, stage split, Snapshot table and gate, engine verdict with counts and
  divergences, `go` or `no-go`, and "surprises / things S1 must change" (note any change S0 forces in
  `02-fork-stream-mode.md`, including the `mode_get` modes 6/7/25 and the formatter-extras question).

## The gate

- **Both gates pass (latency: C6 pooled p50 <= 0.9 ms and p95 <= 1.5 ms; Snapshot, as revised after
  the first verdict: p95 <= 5 ms per lock-held build at every measured size, idle and loaded, for the
  Snapshot with the 500-row window at 80x24 and 200x60 and one 500-row chunk at 200x60):** the verdict
  is **go**. Continue with 006.
- **Either gate fails: STOP.** Stages 006 to 014 do not run. Record `no-go` and the fallback (option B,
  `05-distribution.md` upstream route; a Snapshot-gate miss means redesigning the Snapshot before any
  S1) in the findings, commit, and **report to the user** with the numbers. Do not retune the gate, add
  warm-up, or rerun until it passes; at most rerun once if a run was invalidated by machine load, and
  say so.

## Commit

Two commits on the Keitora branch:

```
test(spike): record the byte stream prototype results

Co-Authored-By: Claude Opus 5.5 <noreply@anthropic.com>
```
```
plan(perf): record the terminal byte stream prototype findings and verdict

Co-Authored-By: Claude Opus 5.5 <noreply@anthropic.com>
```

## Outcome

- First verdict (2000-row window): **no-go**, the Snapshot gate missed (80x24 loaded p95 5.087 ms).
- Revision (500-row window, cell budget, chunked history; proposal Decisions item 3): **go**. Latency
  results stand (C6 p50 0.357 / p95 0.595 ms); every revised Snapshot cell passes, worst p95 2.837 ms
  (200x60 idle); the 500-row chunk cell is bounded by proxy (`01-prototype.md`, "Revision: 500-row
  window"). Engine verdict (a) alacritty. Continue with 006.
