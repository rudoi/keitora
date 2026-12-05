# Attribution: where a loaded keystroke's time goes

Measured on 2026-12-04, attribution only (no scheduling changes exist; see the proposal's "Scope
change"). Every figure is the median over the runs named; raw outputs stayed local in a scratch
folder. Placeholder names only (see `AGENTS.md`).

## Method

| Field | Value |
|---|---|
| Branch head | `fb1e837b` (merge-base with `main`: `a47fcafc`) |
| CPU | AMD Ryzen 9 9950X, 16 cores, 32 logical CPUs |
| RAM free at start | about 83 GB |
| Display | 240 Hz (same machine as the 0237 baseline) |
| OS | Windows 11, build 26100 |
| Build | `scripts/perf.ps1`: release, `--features keitora-harness/perf` (counters on, no `tracy`) |
| Fork server | the pinned sidecar, `0.9.5-keitora.ff4c42535533`, with the perf server vars (`KEITORA_PERF_INPUT_RENDER`, `KEITORA_PERF_INTERACTIVE`, `KEITORA_PERF_TIMER`) |
| Environment | every `HERDR_*` and `XDG_*` unset; TMP/TEMP on `D:`; fresh `KEITORA_CONFIG_HOME` / `KEITORA_DATA_DIR` per invocation, deleted afterwards |

Runs (in order):

| # | What | How | Valid runs |
|---|---|---|---|
| 1 | `focus-typing-mock-loaded`, `focus-typing-scale-loaded`, `cpu:2xcores` | `pwsh scripts/perf.ps1 --load cpu:2xcores --confirm-quiet --runs 5 --warmup 1` | 5 + 5 |
| 1b | Recheck of `focus-typing-mock-loaded`, `cpu:2xcores` (see "Injector anomaly") | same, `--only focus-typing-mock-loaded --runs 2 --warmup 0` | 2 |
| 2 | `focus-typing-isolated-redraw-loaded`, `cpu:2xcores` | `pwsh scripts/perf.ps1 --live isolated-patched --load cpu:2xcores --confirm-quiet --only focus-typing-isolated-redraw-loaded --runs 5 --warmup 1` | **0: broken** (see Problems) |
| 2' | The same app run with 100 keys instead of 500, `cpu:2xcores` | `keitora-harness perf typing --terminals isolated-patched --pane-agent fake-redraw --keys 100 --runs 3`, beside `keitora-loadgen --profile cpu:2xcores`, bracketed by `live-snapshot.ps1` before/after | 3 measured of 5 (plus a valid warm-up; 9 repeats less 1 flagged) |
| 2'-trace | 2' with `KEITORA_PERF_TRACE=1`, `cpu:2xcores` | as 2' | **0 of 14 attempts** (see Problems) |
| 3a | Mock suites, `mixed` | `pwsh scripts/perf.ps1 --load mixed --load-scratch <empty> --confirm-quiet --runs 5 --warmup 1` | 5 + 5 |
| 3b | 2' under `mixed` | as 2', `keitora-loadgen --profile mixed --scratch <empty>` | 5 |
| 3b-trace | 3b with `KEITORA_PERF_TRACE=1` (stands in for the `cpu:2xcores` trace) | as 3b | 2 (warm-up + 1) |
| 4 | `focus-typing-isolated-patched` (shell), quiet | `pwsh scripts/perf.ps1 --live isolated-patched --only focus-typing-isolated-patched --runs 1 --warmup 1 --no-confirm` | 1 (3 repeats x 500 keys) |
| 4b | 2' quiet (no load), untraced and traced | as 2', no loadgen | 2 + 1 traced |

Every isolated invocation ended with the guard's `private_server_teardown: clean (private panes
left Some(0), live panes none -> none, live identity and shared state unchanged)` and the
`live-snapshot.ps1` compare `ok: live servers, the Keitora home and herdr folders unchanged`.
The guard never refused.

**Background (caveat).** The person stated the machine quiet; no build ran at any point (no
`cl.exe`, `link.exe`, UBT, MSBuild, or a cargo/rustc not started by these runs), and no game.
Present throughout: 11 idle Claude Code and 2 idle Codex sessions with their node helpers, an idle
game launcher, a creative-suite helper, and the person's own running Keitora and herdr. Sampled
total CPU between runs was 4 to 24%, with short spikes to 56 to 60% from other processes (another
tool's `git` at one core each for a minute, a background downloader at a third of a core, a chat
app at two thirds of a core). Those spikes fell between or across the later isolated attempts, not
in runs 1, 3a or 4.

## Hops

`t0` is the harness injector thread's wake for the key. `t0_to_stdin` ends when
`ByteStream::send` returns on the UI thread (it covers the injector → UI-thread handoff, not the
stream writer). `frame_read_to_painted` runs from the echo frame's read to the frame callback after
its paint. ms; over-columns are sample counts per run (300 keys per mock run; 300 pooled keys per
isolated run).

| Profile | Suite | Runs | Hop | p50 | p95 | p99 | max | over 16.7 ms | over 33 ms | over 100 ms |
|---|---|---|---|---|---|---|---|---|---|---|
| `cpu:2xcores` | `focus-typing-mock-loaded` | 5 | `t0_to_painted` | 2.7 | 5.0 | **38.0** | **54.1** | 5 | 4 | 0 |
| `cpu:2xcores` | `focus-typing-mock-loaded` | 5 | `ui_read_to_presented` | 1.2 | 1.5 | 1.8 | 4.4 | 0 | 0 | 0 |
| `cpu:2xcores` | `focus-typing-mock-loaded` | 5 | `injector_late` | 38.6 | 58.1 | 62.2 | 65.6 | 216 | 192 | 0 |
| `cpu:2xcores` | `focus-typing-mock-loaded` | 5 | `t0_to_stdin` | 0.0 | 0.2 | 13.8 | 34.5 | 3 | 1 | 0 |
| `cpu:2xcores` | `focus-typing-mock-loaded` | 5 | `frame_read_to_painted` | 2.4 | 4.7 | 5.9 | 53.7 | 2 | 2 | 0 |
| `cpu:2xcores` | `focus-typing-mock-loaded` (recheck) | 2 | `t0_to_painted` | 2.9 | 5.0 | 19.3 | 29.5 | 4 | 0 | 0 |
| `cpu:2xcores` | `focus-typing-mock-loaded` (recheck) | 2 | `ui_read_to_presented` | 1.0 | 1.3 | 1.4 | 3.2 | 0 | 0 | 0 |
| `cpu:2xcores` | `focus-typing-mock-loaded` (recheck) | 2 | `injector_late` | 0.3 | 0.5 | 0.5 | 0.5 | 0 | 0 | 0 |
| `cpu:2xcores` | `focus-typing-mock-loaded` (recheck) | 2 | `t0_to_stdin` | 0.0 | 0.1 | 13.4 | 19.7 | 2.5 | 0 | 0 |
| `cpu:2xcores` | `focus-typing-scale-loaded` | 5 | `t0_to_painted` | 2.5 | 6.5 | **27.4** | **52.9** | 5 | 3 | 0 |
| `cpu:2xcores` | `focus-typing-scale-loaded` | 5 | `ui_read_to_presented` | 1.4 | 2.1 | 3.1 | 9.0 | 0 | 0 | 0 |
| `cpu:2xcores` | `focus-typing-scale-loaded` | 5 | `injector_late` | 39.1 | 57.0 | 61.8 | 81.2 | 210 | 194 | 0 |
| `cpu:2xcores` | `focus-typing-scale-loaded` | 5 | `t0_to_stdin` | 0.0 | 0.4 | 24.8 | 44.9 | 5 | 3 | 0 |
| `cpu:2xcores` | `focus-typing-scale-loaded` | 5 | `frame_read_to_painted` | 2.4 | 4.8 | 7.0 | 12.0 | 0 | 0 | 0 |
| `cpu:2xcores` | isolated redraw, 100 keys | 3 | `t0_to_painted` | **33.5** | 62.5 | **76.0** | 87.5 | **300** | 156 | 0 |
| `cpu:2xcores` | isolated redraw, 100 keys | 3 | `ui_read_to_presented` | 1.0 | 1.4 | 1.7 | 4.2 | 0 | 0 | 0 |
| `cpu:2xcores` | isolated redraw, 100 keys | 3 | `injector_late` | 0.3 | 0.5 | 0.5 | 0.5 | 0 | 0 | 0 |
| `cpu:2xcores` | isolated redraw, 100 keys | 3 | `t0_to_stdin` | 0.0 | 0.3 | 0.9 | 1.4 | 0 | 0 | 0 |
| `cpu:2xcores` | isolated redraw, 100 keys | 3 | `stdin_to_echo_frame` | **30.3** | 60.3 | **71.9** | 85.3 | **300** | 129 | 0 |
| `cpu:2xcores` | isolated redraw, 100 keys | 3 | `frame_read_to_painted` | 2.5 | 4.5 | 4.7 | 7.4 | 0 | 0 | 0 |
| `mixed` | `focus-typing-mock-loaded` | 5 | `t0_to_painted` | 2.4 | 5.2 | 5.5 | 6.2 | 0 | 0 | 0 |
| `mixed` | `focus-typing-mock-loaded` | 5 | `ui_read_to_presented` | 1.4 | 1.7 | 1.9 | 3.3 | 0 | 0 | 0 |
| `mixed` | `focus-typing-mock-loaded` | 5 | `injector_late` | 0.3 | 0.5 | 0.6 | 1.1 | 0 | 0 | 0 |
| `mixed` | `focus-typing-scale-loaded` | 5 | `t0_to_painted` | 2.7 | 5.3 | 10.0 | 13.1 | 0 | 0 | 0 |
| `mixed` | `focus-typing-scale-loaded` | 5 | `ui_read_to_presented` | 1.7 | 2.0 | 2.2 | 9.9 | 0 | 0 | 0 |
| `mixed` | `focus-typing-scale-loaded` | 5 | `injector_late` | 0.3 | 0.5 | 0.9 | 1.4 | 0 | 0 | 0 |
| `mixed` | isolated redraw, 100 keys | 5 | `t0_to_painted` | 4.3 | 9.1 | 10.2 | 13.3 | 0 | 0 | 0 |
| `mixed` | isolated redraw, 100 keys | 5 | `ui_read_to_presented` | 1.6 | 4.1 | 5.0 | 5.6 | 0 | 0 | 0 |
| `mixed` | isolated redraw, 100 keys | 5 | `injector_late` | 0.3 | 0.5 | 0.6 | 0.8 | 0 | 0 | 0 |
| `mixed` | isolated redraw, 100 keys | 5 | `stdin_to_echo_frame` | 0.6 | 2.4 | 3.2 | 8.9 | 0 | 0 | 0 |
| none | isolated redraw, 100 keys | 2 | `t0_to_painted` | 3.5 | 6.4 | 8.7 | 9.7 | 0 | 0 | 0 |
| none | isolated redraw, 100 keys | 2 | `ui_read_to_presented` | 1.2 | 1.6 | 3.9 | 4.4 | 0 | 0 | 0 |
| none | isolated redraw, 100 keys | 2 | `stdin_to_echo_frame` | 0.4 | 1.4 | 1.8 | 6.8 | 0 | 0 | 0 |
| none | `focus-typing-isolated-patched` (shell) | 1 | `t0_to_painted` | 2.9 | 5.1 | 6.8 | 8.7 | 0 | 0 | 0 |
| none | `focus-typing-isolated-patched` (shell) | 1 | `ui_read_to_presented` | 1.1 | 1.5 | 3.3 | 4.9 | 0 | 0 | 0 |
| none | `focus-typing-isolated-patched` (shell) | 1 | `stdin_to_echo_frame` | 0.2 | 0.4 | 0.5 | 1.1 | 0 | 0 | 0 |

In the isolated `cpu:2xcores` set, one of the three runs (two pooled repeats) had a stall of
about one second in `stdin_to_echo_frame` (its p99 995 ms, max 1,020 ms); the medians above
hide it.

### Which hop the slow mock keys are in

Over the ten `cpu:2xcores` mock runs (run 1), 52 keys went over 16.7 ms end to end. Of those,
**36 (69%) were slow in `t0_to_stdin`** (the injector → UI handoff) and **14 (27%) in
`frame_read_to_painted`**, which in every mock-suite case was `ui_presented_to_painted` (after the
`Present`, waiting for the frame callback; one sample reached 52.6 ms). The remaining 2 were slow
only in sum. `ui_read_to_presented` was over 16.7 ms for 2 keys in total.

## Waits

Lock waits from the counters (`counters.hist.*`, µs). p95 is the median of the runs' p95; max is
the largest over the runs.

| Profile | Suite | `stream_send_lock_wait` p95 / max | `stream_reader_lock_wait` p95 / max | `injector_late` p99 | Tracy: longest runnable-but-not-running gap per thread |
|---|---|---|---|---|---|
| `cpu:2xcores` | `focus-typing-mock-loaded` | 0 / 0 | 0 / 0 | 62.2 ms (recheck 0.5 ms) | needs a person |
| `cpu:2xcores` | `focus-typing-scale-loaded` | 0 / 1 | 0 / 31 | 61.8 ms | needs a person |
| `cpu:2xcores` | isolated redraw, 100 keys | 0 / 0 | 0 / 0 | 0.5 ms | needs a person |
| `mixed` | `focus-typing-mock-loaded` | 1 / 14 | 0 / 0 | 0.6 ms | needs a person |
| `mixed` | `focus-typing-scale-loaded` | 0 / 13 | 0 / 8 | 0.9 ms | needs a person |
| `mixed` | isolated redraw, 100 keys | 0 / 1 | 0 / 0 | 0.6 ms | needs a person |
| none | isolated redraw / shell | 0 / 0 | 0 / 0 | 0.6 ms | needs a person |

Hidden-pane parsing on `focus-typing-scale-loaded` (`cpu:2xcores`): `pump_hidden_us` p95 35 to
63 µs, max 152 µs per wake; the visible pump p95 5 to 7 µs.

## Fork trace

The byte-stream fork writes no `render` / `frame_written` events: the server forwards pty bytes
as they are read, so the path is `input_read` (server reads the key from the client) →
`pty_write` (to the agent's ConPTY) → `pty_read` (the agent's output back) → `stream_written` (to
the client). One `input_read` of at most 4 bytes per key, matched to the next events of each kind
before the next key; 305 keys per trace (300 typed plus the gate keys between repeats). ms.

| Load | Gap | p50 | p95 | p99 | max | over 16.7 ms |
|---|---|---|---|---|---|---|
| none | `input_read` → `pty_write` (server) | 0.05 | 0.08 | 0.10 | 0.13 | 0 |
| none | `pty_write` → `pty_read` (ConPTY + agent) | 0.20 | 0.31 | 0.38 | 7.97 | 0 |
| none | `pty_read` → `stream_written` (server) | 0.05 | 0.07 | 0.09 | 0.11 | 0 |
| none | `input_read` → first `stream_written` | 0.30 | 0.44 | 0.52 | 8.06 | 0 |
| `mixed` | `input_read` → `pty_write` (server) | 0.07 | 0.09 | 0.11 | 0.14 | 0 |
| `mixed` | `pty_write` → `pty_read` (ConPTY + agent) | 0.28 | 0.62 | 3.37 | **301.8** | 1 |
| `mixed` | `pty_read` → `stream_written` (server) | 0.07 | 0.08 | 0.10 | 0.17 | 0 |
| `mixed` | `input_read` → first `stream_written` | 0.42 | 0.76 | 3.53 | 301.9 | 1 |
| `cpu:2xcores` | every gap | not taken: no traced run reached typing (see Problems) | | | | |

The traced `mixed` warm-up agrees (ConPTY + agent p99 4.6 ms, max 108 ms; server hops p99 ≤ 0.24
ms).

## Comparison with the 0237 baseline

0237 figures are from `plans/0237-perf-baseline-at-scale/results.md` "Loaded results" (one
invocation of 3 runs each); these are 5 runs.

| Profile | Suite | Hop | 0237 p50 / p95 / p99 / max | Now p50 / p95 / p99 / max | 0237 over 16.7 / 33 | Now over 16.7 / 33 |
|---|---|---|---|---|---|---|
| `cpu:2xcores` | mock | `t0_to_painted` | 3.5 / 5.6 / 40.0 / 67.1 | 2.7 / 5.0 / 38.0 / 54.1 | 9 / 6 | 5 / 4 |
| `cpu:2xcores` | mock | `ui_read_to_presented` | 1.3 / 1.5 / 2.3 / 4.6 | 1.2 / 1.5 / 1.8 / 4.4 | 0 / 0 | 0 / 0 |
| `cpu:2xcores` | scale | `t0_to_painted` | 2.4 / 11.2 / 45.2 / 71.0 | 2.5 / 6.5 / 27.4 / 52.9 | 14 / 9 | 5 / 3 |
| `cpu:2xcores` | scale | `ui_read_to_presented` | 1.6 / 2.0 / 2.7 / 10.1 | 1.4 / 2.1 / 3.1 / 9.0 | 0 / 0 | 0 / 0 |
| `mixed` | mock | `t0_to_painted` | 2.5 / 6.1 / 6.5 / 7.0 | 2.4 / 5.2 / 5.5 / 6.2 | 0 / 0 | 0 / 0 |
| `mixed` | scale | `t0_to_painted` | 2.5 / 6.2 / 8.0 / 14.5 | 2.7 / 5.3 / 10.0 / 13.1 | 0 / 0 | 0 / 0 |
| any | isolated redraw | `stdin_to_echo_frame` | not run | `cpu:2xcores` 30.3 / 60.3 / 71.9 / 85.3; `mixed` 0.6 / 2.4 / 3.2 / 8.9; quiet 0.4 / 1.4 / 1.8 / 6.8 | – | 300 / 129 (`cpu:2xcores`) |
| none | isolated shell | `stdin_to_echo_frame` | baseline p50 0.282 | 0.23 / 0.39 / 0.52 / 1.09 | – | 0 / 0 |

The same shape as 0237: the UI's own share stays at 1 to 3 ms p99 under every load, and the mock
tail under `cpu:2xcores` is still tens of ms (p99 19 to 38 ms across invocations, max 30 to
54 ms), with run-to-run spread wide enough (per-run p99 9.6 to 57.4 ms) that the small
improvement against 0237 is not a change. Nothing in this branch changes scheduling, so none is
expected.

## Verdict

One line per thread or hop. Evidence rows are in the tables above.

- **UI thread, its own work** (`ui_read_to_presented`): **does not wait.** p99 1.4 to 3.1 ms, max
  ≤ 9.9 ms under every load; 2 of 52 slow mock keys.
- **Injector → UI handoff** (`t0_to_stdin`: injector thread after its stamp, the channel, the UI
  thread's wake for the posted key): **waits; holds the mock-path tail.** 36 of 52 slow keys
  (69%), p99 13.4 to 24.8 ms, max 19.7 to 44.9 ms under `cpu:2xcores`; under 1.5 ms max under
  `mixed` and in the isolated runs. It stays when the injector wakes on time (recheck:
  `injector_late` p99 0.5 ms, `t0_to_stdin` p99 13.4 ms), so it is not only a late injector. The
  counters cannot say whether the injector thread was preempted after stamping or the UI thread
  woke late: the `keitora.input_handoff` zone in Tracy splits it (needs a person). A real key
  arrives as a window message, not through this channel, so part of this tail may be harness.
- **UI frame callback after `Present`** (`ui_presented_to_painted`): **waits, sometimes.** 14 of
  52 slow mock keys (27%), max 52.6 ms; frame pacing territory.
- **Stream send lock / reader lock**: **does not wait.** p95 0 to 1 µs, max ≤ 31 µs in every run,
  mock and isolated, under every load.
- **Stream writer, reader and pipe threads** (no separate stamp): mock path **does not wait**
  (`stdin_to_echo_frame` max ≤ 1.7 ms under `cpu:2xcores`). On the isolated path they sit inside
  `stdin_to_echo_frame` with the server, ConPTY and the agent; not split under `cpu:2xcores`.
- **Fork server** (`input_read` → `pty_write`, `pty_read` → `stream_written`): **does not wait**
  where traced: p99 ≤ 0.11 ms quiet and under `mixed`. Not traced under `cpu:2xcores`.
- **Agent + ConPTY** (`pty_write` → `pty_read`): **waits; holds the real-agent path.** Under
  `mixed` p99 3.4 ms (quiet 0.38 ms) with single stalls of 108 and 302 ms. Under `cpu:2xcores`
  `stdin_to_echo_frame` is p50 30 ms, p99 72 ms, every key over 16.7 ms, plus one ~1 s stall,
  while every app-side hop stays under 2 ms (`t0_to_stdin` p99 0.9 ms, `frame_read_to_painted`
  p99 4.7 ms) and the lock waits are zero; by elimination the time is in the echo round trip
  outside the UI, and the `mixed` trace puts the server's own share at sub-ms, which leaves ConPTY
  and the agent. The `cpu:2xcores` split itself is unconfirmed (no trace).
- **Hidden-pane parsing**: **not on the tail.** `pump_hidden_us` max 152 µs; the scale suite's
  tail is no worse than the mock's (p99 27.4 vs 38.0 ms).

**Which hop holds the tail:** on the real-agent path, the **agent/ConPTY echo round trip**
(`stdin_to_echo_frame`): under `cpu:2xcores` it is the whole keystroke, median included, and it
is 10 to 15 times what the mock path loses. On the mock path, the **injector → UI handoff**
(about 70% of slow keys), then the **post-present frame callback** (about 27%).

**Follow-ups this points to:**
1. **A new hop-reduction task (first):** fewer scheduled hops between the key and the echo on the
   real path (server → ConPTY → agent → ConPTY → server); priority raises are out of scope, so
   fewer hops is the lever left. Start it with a traced `cpu:2xcores` run (it needs the harness
   fixes in Problems first) to confirm the ConPTY/agent split.
2. **256 (present-on-input), secondary:** the post-present frame-callback wait is about a quarter
   of the slow mock keys (max 52.6 ms). It cannot touch the agent round trip.
3. **Before tuning the handoff:** a Tracy session (`keitora.input_handoff`) or a UI-receipt stamp,
   to tell harness from product in `t0_to_stdin`.
4. **Not indicated:** 252 (lock split): the locks never wait (max 31 µs). 251 (hidden-pane
   parsing): no tail effect.

## Problems

- **`focus-typing-isolated-redraw-loaded` is broken as defined.** Every repeat echoes exactly 114
  of 500 keys and drops 386, with or without load, so every run fails the suite's
  `repeats_pooled ≥ 1` check (exit 2). 114 keys is about where the fake agent's prompt row
  (`<name>>` plus the typed text) reaches the 120-column edge; the redraw mode then moves up a
  fixed three rows, so once the prompt row wraps the frame stops lining up. With 100 keys every
  key echoed. The isolated rows above therefore come from direct `keitora-harness` runs with
  `--keys 100` beside a hand-started `keitora-loadgen` (same app run, same guards, bracketed by
  `live-snapshot.ps1`), not from `keitora-perf`. Fix: fewer keys in the suite, a wider grid, or a
  redraw that counts the prompt row's wrapped lines. Needs a task.
- **Isolated runs mostly fail to start under `cpu:2xcores`.** 23 attempts, 4 reached typing (one warm-up and the 3 measured runs): 13 "the shown
  pane never reached a bare prompt" (the 30 s start timeout; in the failed traces the shell's
  output trickles in until about 34 s), 6 "the private herdr server did not start: aborted: herdr
  status server --json timed out", 1 repeat flagged "the fake agent did not exit on a typed exit".
  All 14 traced attempts failed, so there is no `cpu:2xcores` fork trace; the `mixed` trace stands
  in. The first four attempts passed and all 19 later ones failed, while other processes'
  background load was rising (see Background); the start timeouts are fixed in code and were not
  changed. Under `mixed` and quiet every attempt passed.
- **Injector anomaly in run 1.** `injector_late` was p50 39 ms (p99 62 ms) in all ten run-1
  runs, but 0.3 ms in the recheck under the same profile 30 minutes later and in every isolated
  `cpu:2xcores` run. Cause unknown. `t0` is the injector's actual wake, so a late injector shifts
  the key schedule but does not enter `t0_to_painted`, and the handoff tail is present in the
  recheck too.
- No guard refusal, no hang, no process killed; every private server and loadgen ended on its own
  handle, and the live servers and the Keitora home were unchanged after every invocation.
