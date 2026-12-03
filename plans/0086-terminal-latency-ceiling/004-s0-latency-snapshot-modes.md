# 004 — S0: `latency` and `snapshot` modes

**Sequential.** After 003; before 005. Rules: `000-prompt.md`.

## Goal

`stream-probe latency` (option C over the tap, option B over the Controller path, both with the same
`t_in`/`t_out` definition), the stage split from the server trace, extra attached clients, and
`stream-probe snapshot`. After this stage 005 only has to run the matrix.

## Prerequisites

- 003 committed (cadences, bursty load, `--hold-secs`).
- Both fork exes from 001 still present (B at `target-keitora`, C at `target-s0`).

## Implementation

Follow `01-prototype.md`, "Probe client" (Latency measurement, Server CPU), "Latency gate and matrix"
(stage split, extra clients) and "Snapshot cost":
1. `latency --transport frames|stream --cadence ... --keys N --load-panes K --extra-clients M ...`:
   - stream: `Hello`/`Select` the typed pane, start the load panes **after** `Select`, write `Input`
     records on the cadence; `t_in` = QPC (`inject::now()`) right before the socket write, `t_out` = QPC
     when the read returning the first `Bytes` record that contains the key's byte returns;
   - frames: `Controller::input_bytes` and `ControlEvent::Frame` read time (the 0083 definition);
   - per-key records, dropped keys counted separately, percentiles from `workload::percentile`
     (n, p50, p95, p99, max).
2. Extra stream clients: `Hello(mode 1)` + `Select` connections to the same pane that read and discard.
3. Stage split: read the `KEITORA_PERF_TRACE` file (`<event> <ticks> <id> <extra>`, first line = QPC
   frequency), match each `Input` to the next `stream_read` for the typed pane's raw id, report the median
   `stream_read -> stream_pushed -> stream_written -> client read`. Do **not** extend `perf-analyze`.
4. Server CPU: take `cpu_during_command.server_pct_of_one_core` from `probe isolated-run`; support the
   typing and idle-with-load pair (same load, same wall time) and report `typing - idle`.
5. `snapshot --size 80x24|200x60 --recent-rows N --samples N`: fill history to the 10 MB cap with
   `burst_cmd` until `pane read --source recent` stops growing (corrected: that read is capped at 1000
   rows, so the fill writes the cap plus one burst instead; see `01-prototype.md`, Snapshot cost), send `SnapshotReq` 50 ms apart, idle and
   under `bursty_load_cmd`, resize via `Controller::resize` for 200x60 then `detach` that controller;
   report `build_ns` p50/p95/max and Snapshot byte size.
6. Output: one scrubbed JSON per cell through `Scrubber`/`scrubbed_pretty` into
   `spikes/gpui-term/results/perf/`.
7. Tests (`#[cfg(test)]`, against a fake tap server on loopback, no herdr): `t_in`/`t_out` pairing with
   out-of-order and duplicate echoes; a dropped key is counted as dropped, never as fast; percentile
   edge cases (n = 1, ties); the trace parser (frequency line, malformed lines skipped, the `Input` to
   `stream_read` match for the right pane id only); typing-minus-idle arithmetic; extra clients receive
   and discard without affecting the typed pane's numbers; every committed JSON passes the scrubber
   (a unit test feeds a string containing a user home path and a hostname and asserts it is removed).

## Validation

From `spikes/gpui-term`, after the tasklist check:
```powershell
cargo test -p gpui-term-core -j 4
cargo clippy -p gpui-term-core -j 4 --all-targets
```
Expected: all pass, no warnings. Then **one short smoke through the guards** per mode (not matrix data):
`isolated-run` of the C build (`KEITORA_PERF_STREAM=1`, `KEITORA_PERF_STREAM_PORT_FILE`, `KEITORA_PERF_TRACE`
under the isolated home, **no** `KEITORA_PERF_STREAM_GRID`) with `latency --transport stream --keys 40
--load-panes 0`, `latency --transport frames` against the B build, and `snapshot --samples 5 --recent-rows
200`. Expected: non-empty `live_identity_changes`/`live_leaks`/`shared_state_changes` are all empty,
the JSON has plausible (non-zero, sub-100 ms) numbers, nothing is committed from the smoke except code.
Afterwards `tasklist` shows no leftover process from the run and the live server is unchanged.

## Commit

```
feat(spike): measure stream and frame typing latency and snapshot build cost over an isolated server

Co-Authored-By: Claude Opus 5.5 <noreply@anthropic.com>
```
