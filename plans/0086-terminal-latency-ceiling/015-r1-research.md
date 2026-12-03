# 015 — R1: stock herdr slow-key share (OPTIONAL, skippable)

**Optional.** Nothing before it waits for it and nothing after it exists; skip it freely. Offer it to the
user if the S0 gate failed (option B fallback), where it matters most. Sequential within itself
(R1-a, then R1-b, then R1-c), last overall. It can run any time after stage 004 (it needs `stream-probe
latency --transport frames` and the cadence options), so after a no-go it is the one stage that may
still run. Rules: `000-prompt.md`; run only when the machine is quiet.

## Goal

Answer `06-research.md`'s question: what sets stock herdr's slow-key share (hidden-only render attempts,
the previous key's cursor-hold render, which clients can see which panes), with numbers.

## Prerequisites

- 004 committed (the probe's frames latency mode, `--cadence fixed<ms>`/`human`, `--load-panes`).
- The `keitora` fork build (option B) exists; R1-a needs one extra scratch build from the branch
  `keitora-r1`: `git -C D:/repos/keitora-herdr worktree add D:/repos/keitora-herdr-r1 -b keitora-r1 keitora`.
  `keitora-r1` is **never merged or pushed**.

## Implementation

Follow `06-research.md`:
1. R1-a in `D:/repos/keitora-herdr-r1`: the `KEITORA_PERF_HIDDEN_NO_GATE` switch and the `hidden_attempt`
   trace event as specified; unit-test the switch parsing (`perf_flags`).
2. In the spike: the slow-key analysis (slow share, cursor-render-before, hidden-before counts, dropped
   keys counted separately) as pure functions over the trace and per-key records, unit-tested with
   synthetic traces including the 10 ms threshold edge.
3. Runs R1-a (switch off/on, same seed and load, 6 hidden load panes, `--cadence human`), R1-b (cadence
   sweep `fixed20, 35, 50, 80, 120, human` at 0 and 6 load panes), R1-c (visibility sweep V0, V1, V3,
   V6), 3 runs of 500 keys per cell, stock flags except as stated, all through `probe isolated-run`.
4. Scrubbed JSON in `spikes/gpui-term/results/perf/`; findings appended to `06-research.md` under a
   heading *R1 findings* (do not edit the rest).

## Validation

- Spike: `cargo test -p gpui-term-core -j 4` from `spikes/gpui-term`, no warnings; fork `keitora-r1`:
  `cargo test --locked -j 4 -p herdr --bins perf_flags` with `$env:ZIG` set and a separate `--target-dir`.
- Each run: empty `live_identity_changes`, `live_leaks`, `shared_state_changes`; nothing left running;
  no `.keitora`/`.herdr` writes; raw traces stay in `results/raw/`; committed JSON scrubbed.
- The findings state, per experiment, which reading from `06-research.md` the data supports, with the
  slow-share numbers (pooled and per-run range) and what it means for the upstream patches.

## Commit

Fork, on `keitora-r1`:
```
perf(stream): add an opt-in switch to skip the render gate stamp on hidden-only attempts

Co-Authored-By: Claude Opus 5.5 <noreply@anthropic.com>
```
Keitora branch:
```
feat(spike): analyse slow keystroke share from probe traces
```
```
plan(perf): record the slow keystroke research findings
```
(each of the Keitora commits ends with a blank line and the `Co-Authored-By: Claude Opus 5.5
<noreply@anthropic.com>` trailer.)
